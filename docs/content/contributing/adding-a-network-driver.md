+++
title = "Adding a network driver"
description = "How to implement a Hypercolor network driver: the driver-api boundary, sessions and frame delivery, discovery, pairing, bounded I/O, registration, and the conformance tests."
weight = 40
+++

Network drivers live in their own crates behind the stable
`hypercolor-driver-api` boundary. This page walks through a new one, from the
descriptor to the tests that hold it to the shared contract.

Read `crates/hypercolor-driver-wiz` next to it. It is the smallest complete
driver: one UDP port, broadcast discovery, no pairing. For more, look at
`hypercolor-driver-twinkly` (HTTP login plus UDP frames),
`hypercolor-driver-nanoleaf` (pairing and touch input), or
`hypercolor-driver-lifx` (a strict message budget).

Two checks before you start:

- If the device accepts sACN, Art-Net, or DDP, it already works through the
  [pixel controller driver](@/hardware/pixel-controllers.md) with no new code.
- USB, HID, and SMBus devices belong in `hypercolor-hal`; see
  [Adding a driver](@/contributing/adding-a-driver.md).

If a coding agent does the work, have it load the `network-driver-development`
skill in `.agents/skills/`. It holds the edge cases and review lessons this page
leaves out. If `docs/specs/` has nothing on the protocol yet, the
`protocol-research` skill beside it covers finding, capturing, and writing down
how a network light talks.

---

## The driver-api boundary

`hypercolor-driver-api` defines every trait and type the daemon needs from a driver. The
dependency rule is strict. Each arrow points from a crate to one that depends on it:

```
hypercolor-types ──▶ hypercolor-driver-api ──▶ hypercolor-driver-support
                          │           │                     │
                          │           ╰──────────┬──────────╯
                          ▼                      ▼
                 hypercolor-network       your-driver-crate
                     (registry)                  │
                          │                      │
                          ╰──────────┬───────────╯
                                     ▼
                     hypercolor-driver-builtin (bundle)
```

Never reach into `hypercolor-core` from a driver crate. Core depends on `driver-api`, not
the reverse. The API crate contains only capability contracts and shared wire values. The
support crate owns what drivers share at runtime: sessions, discovery bounds, mDNS, HTTP,
framing, credentials, and control-surface helpers. `hypercolor-network` is only the
`DriverModuleRegistry` and knows no driver by name; protocol logic stays in your crate.
`hypercolor-driver-builtin` is the one place that depends on your crate and puts it in the
registry.

### Key types at a glance

| Type | Module | Role |
|---|---|---|
| `DriverModule` | `driver_api::module` | Capability root: the entry point the host sees |
| `DriverDescriptor` | `driver_api::descriptor` | Static ID, display name, transport kind, schema version |
| `DeviceBackendFactory` | `driver_api::module` | Constructs one finalized output backend |
| `DriverContext` | `driver_api::host` | Host services a backend is built with: live config, installation identity, runtime actions, optional device input |
| `DeviceBackend` | `driver_api::backend` | Adopts discoveries and owns connected-device output |
| `DiscoveryCapability` | `driver_api::driver_discovery` | Async scan returning a `DiscoveryBatch` of observations plus coverage |
| `PairingCapability` | `driver_api::pairing` | `auth_summary`, `pair`, `clear_credentials` |
| `DriverControlProvider` | `driver_api::controls` | Driver-level and device-level control surfaces |
| `DriverRuntimeCacheProvider` | `driver_api::module` | Persist discovery hints across daemon restarts |
| `SessionTable`, `DeviceSession` | `hypercolor_driver_support` | One connection per device, with its opening, closing, and frame delivery |
| `DriverModuleRegistry` | `hypercolor_network` | Host-side lookup and capability dispatch |

---

## Declaring a descriptor

Every driver crate exposes a `static DESCRIPTOR` at crate root. `DriverDescriptor::new`
stamps it with the current `DRIVER_API_SCHEMA_VERSION` automatically; the registry rejects
mismatches at load time.

```rust
use hypercolor_driver_api::DriverDescriptor;
use hypercolor_types::device::DriverTransportKind;

pub static DESCRIPTOR: DriverDescriptor =
    DriverDescriptor::new("acme", "Acme Lights", DriverTransportKind::Network, true, false)
//                         id      display_name    transport             discovery pairing
        .experimental();
```

Set `supports_discovery` to `true` if you implement `DiscoveryCapability`. Set
`supports_pairing` to `true` if you implement `PairingCapability`.

`experimental()` tells users that nobody has run the driver on real hardware yet. Remove it once
someone has. It changes the label and nothing else.

---

## Implementing DriverModule

`DriverModule` is the capability root. Most drivers need no state here, so the struct is empty.
Settings arrive with each call instead: `build` and `discover` receive the current config, and
`DiscoveryRequest` says whether mDNS is enabled and how long the scan may take.

```rust
use std::sync::Arc;

use hypercolor_driver_api::{
    DeviceBackend, DeviceBackendFactory, DiscoveryCapability,
    DriverConfigProvider, DriverConfigView, DriverContext, DriverDescriptor,
    DriverError, DriverModule, OutputBinding,
};
use hypercolor_types::identity::BackendId;

pub struct AcmeDriverModule;

impl DriverModule for AcmeDriverModule {
    fn descriptor(&self) -> &'static DriverDescriptor {
        &DESCRIPTOR
    }

    fn output(&self) -> OutputBinding<'_> {
        OutputBinding::Owned {
            id: BackendId::new(DESCRIPTOR.id).expect("Acme backend ID must be valid"),
            factory: self,
        }
    }

    fn discovery(&self) -> Option<&dyn DiscoveryCapability> {
        Some(self)
    }

    fn config(&self) -> Option<&dyn DriverConfigProvider> {
        Some(self)
    }
}

impl DeviceBackendFactory for AcmeDriverModule {
    fn build(
        &self,
        _context: DriverContext,
        config: DriverConfigView<'_>,
    ) -> Result<Arc<dyn DeviceBackend>, DriverError> {
        let cfg = config.parse_settings::<AcmeConfig>()?;
        Ok(Arc::new(AcmeBackend::new(cfg)))
    }
}
```

`config` is the entry this backend is built for, and the host rebuilds the backend when that
entry changes. `context` carries the host services a backend may keep: a live view of this
driver's config, the installation identity, and retained runtime actions. A driver whose
devices exist only because config names them keeps `context.config` in a
`hypercolor_driver_support::ConfiguredDevices` and resolves every device through it right
before opening; discovery metadata may describe such a device but never authorizes one.

Methods you do not need (`pairing`, `controls`, `runtime_cache`, `presentation`,
`protocol_catalog`) have default implementations that return `None`. Override only what you
support; `DriverModule::module_descriptor` assembles the capability set automatically from
those `Option` returns.

---

## Implementing DeviceBackend

`DeviceBackend` is the hot-path trait the render loop calls on every frame. It is
`Send + Sync` and must not block the async executor.

The backend owns routes. Everything that lives and dies with one connection, the socket
included, belongs in a `DeviceSession` kept in a `SessionTable`:

```rust
use std::sync::Arc;

use hypercolor_driver_api::{
    BackendInfo, DeviceBackend, DeviceFrameSink, DiscoveredDevice, Frame, OutputPolicy,
    SkipReason, Submission,
};
use hypercolor_driver_support::{DeviceSession, Session, SessionTable};
use hypercolor_types::device::{DeviceError, DeviceId};
use tokio::net::UdpSocket;

struct AcmeSession {
    device_id: DeviceId,
    socket: UdpSocket,
}

impl DeviceSession for AcmeSession {
    // Facts fixed at connect, readable without waiting for the session's I/O.
    type Facts = OutputPolicy;

    async fn submit(&mut self, frame: Frame) -> Submission {
        let (colors, attempt) = frame.into_parts();
        // Encode one frame. Called on every render tick; keep allocations minimal.
        // A frame the device already shows settles without touching the wire:
        // return attempt.skip(SkipReason::Unchanged).into();
        let transmission = attempt.start();
        // Send it. A failed send settles with transmission.failed(error).
        transmission.written().into()
    }

    async fn finish(&mut self) -> Result<(), DeviceError> {
        // Say goodbye on the wire, within DeviceSession::CLEANUP.
        Ok(())
    }

    // release(self) gives the transport back. The default just drops the
    // session; a transport whose close can block awaits that there.
}

#[async_trait::async_trait]
impl DeviceBackend for AcmeBackend {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            id: "acme".into(),
            name: "Acme Lights".into(),
            description: "Acme UDP streaming backend".into(),
        }
    }

    fn adopt_device(&self, discovered: &DiscoveredDevice) -> Result<(), DeviceError> {
        // Validate driver metadata, then install the route under discovered.info.id.
        self.routes.insert(discovered)?;
        Ok(())
    }

    async fn connect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        // Runs only when this connect starts an open. The future runs on a
        // task the table owns, so it takes what it needs from `self` up front.
        let id = *id;
        self.sessions
            .open(&id, || {
                let opener = self.opener();
                // Open the UDP socket or handshake as required.
                async move { opener.open_session(id).await }
            })
            .await
    }

    async fn disconnect(&self, id: &DeviceId) -> Result<(), DeviceError> {
        self.sessions.close(id).await
    }

    async fn retire(&self) -> Result<(), DeviceError> {
        self.sessions.retire().await
    }

    async fn write_colors(&self, id: &DeviceId, colors: &[[u8; 3]]) -> Result<(), DeviceError> {
        self.sessions.require(id)?.write(colors).await
    }

    fn frame_sink(&self, id: &DeviceId) -> Option<Arc<dyn DeviceFrameSink>> {
        self.sessions.frame_sink(id)
    }

    fn output_policy(&self, id: &DeviceId) -> Option<OutputPolicy> {
        // Govern how often the render loop sends frames to this device.
        self.sessions.facts(id).map(|cadence| *cadence)
    }
}
```

Each frame carries an `Attempt`, and the receipt says what became of it. `Attempt::start` marks
the first transport I/O and exactly one terminal call settles it: `skip` for a frame that was not
written (`Unchanged`, `Deferred { retry_at }`, or `Superseded`), `reject` for a failure before any
I/O, and on the started `Transmission`, `written`, `answered` for a peer that replied, or `failed`.
Settling consumes it, so a frame cannot report twice, and an attempt dropped unsettled still
reports. `Written` counts bytes of the submitted frame, three per LED, whatever the wire format
adds. A driver that hands the frame to its own worker wraps it in a `MailboxFrame`, moves the
attempt to that worker, and returns `Submission::Pending`. A lane that has to wait for its own
reasons (a quota, a backlog, another application holding the device) answers `Readiness::Deferred`
and skips with its `retry_at`, and the host offers the latest frame again then.

The table keeps the session contract for you. When `disconnect` returns `Ok`, new operations
are revoked, admitted I/O has settled or been cancelled, `finish` ran, tasks started with
`Session::spawn` are joined, and the transport is gone. A frame sink somebody retained holds
an empty slot, so it rejects every frame and keeps no socket alive. A reconnect is a new
session, and a retired backend closes everything and refuses new sessions. Do not add closed
flags, `Drop` hooks, or your own sink for any of that.

Each device has at most one generation Opening or Open at a time, and a closing generation
stays in the table until its transport is gone. Concurrent connects share one open and one
result, a connect waits for a close to finish, and retirement waits for both, so one
session's cleanup can never hit the next, even when device state outlives any one connection.
A device whose target can move uses `open_unless` instead of `open`, which closes a session
that no longer matches before the new open starts.

The table owns every open, so a connect that times out only stops waiting. The open keeps
going under `DeviceSession::OPEN`, and if nobody is waiting when it finishes, the session
closes through normal cleanup. An open that awaits blocking native work sets `OPEN` to
`Duration::MAX`, because dropping that wait would detach the work.

A socket every device of the backend sends from stays on the backend, with each session
holding a reference, so closing one session leaves the others running. `Session::spawn`
aborts its tasks, so a task must be safe to stop at any await. A task that must finish a
write on a link other sessions share stays on the session and stops in `finish` instead,
as OpenRGB's writer does.

`DeviceLifecyclePolicy::default()` gives a 5-second connect timeout with inline execution
and retry on timeout. Override `lifecycle_policy` only when your connect call blocks for
several seconds and you need `ConnectExecution::Background`, for example a DTLS handshake
like Hue's Entertainment API.

---

## Discovery patterns

### WLED: mDNS + HTTP enrichment

WLED discovers via mDNS service type `_wled._tcp.local.` and then asks each controller for
`/json/info` (name, LED count, RGBW flag, firmware) and `/json/cfg` (its physical outputs). It
also probes a list of known IPs, for networks that filter multicast.

The `DiscoveryCapability` implementation loads cached probe targets from the previous run via
`DriverHost::discovery_state().load_cached_json(...)`, merges them with the current config
and tracked devices, then passes the combined list to the scanner:

```rust
#[async_trait::async_trait]
impl DiscoveryCapability for WledDriverModule {
    async fn discover(
        &self,
        host: &dyn DriverHost,
        request: &DiscoveryRequest,
        config: DriverConfigView<'_>,
    ) -> Result<DiscoveryBatch, DriverError> {
        let config = config.parse_settings::<WledConfig>()?;
        let tracked_devices = host.discovery_state().tracked_devices(DESCRIPTOR.id).await;
        let cached_probe_ips = load_cached_probe_ips(host).map_err(DriverError::discovery)?;
        let cached_targets = load_cached_probe_targets(host).map_err(DriverError::discovery)?;
        let known_targets = resolve_wled_probe_targets_from_sources(
            &config, &tracked_devices, &cached_probe_ips, &cached_targets,
        );
        let mdns = request.mdns_enabled.then_some(MdnsScope::Network);
        let mut scanner = WledScanner::with_known_targets(known_targets, mdns, request.timeout)
            .with_tracked(tracked_fingerprints_by_ip(&tracked_devices));
        scanner.scan().await.map_err(DriverError::discovery)
    }
}
```

Device fingerprints use `DeviceFingerprint::mint(FingerprintNamespace::Net, "wled", mac)`
rather than the IP address, so a DHCP reassignment keeps the same `DeviceId`.

### Reporting what a scan covered

A scan returns observations plus coverage, and the host treats them differently:

- **Observations always apply.** `DiscoveryObservation::Device` carries a verified description.
  `DiscoveryObservation::Present` carries the fingerprint of a device the host already tracks
  (take it from `DriverTrackedDevice`) that answered but could not be described. It renews the
  device without touching its routes, capabilities, or metadata, so never rebuild a record from
  tracked or cached fields to keep a device alive.
- **Coverage decides retirement.** A `CoverageGap` is anything that could hide a device, and it
  has one of two scopes. `CoverageGap::DeviceUnverified` names one tracked device: the host holds
  that device as if seen and the rest of the target can still retire. Every other gap (a failed
  send, a receive failure, a cancelled probe, a truncated admission, a discovery source that
  could not run) covers the whole target, so nothing retires. An intended collection window
  ending is complete, and so is a known target that never answered.
- **Errors mean nothing ran.** Return `Err` only when discovery could not start at all. One
  failed source must not throw away what the others found.

Bound what unsolicited replies can make a scan do with `hypercolor_driver_support::discovery`.
`CandidateAdmission` caps retained candidates before any state grows and reserves room for
configured and tracked targets. `probe_candidates` bounds concurrency under a deadline. Both
hand back the gaps their bounds cost. Pass tracked hosts to `MdnsBrowser::scan` so a flood
of advertisements cannot crowd them out.

### Govee: UDP multicast + optional cloud fallback

Govee has no mDNS. Discovery sends a JSON scan command to the multicast address
`239.255.255.250:4001`; devices respond on port `4002`. Each device is then reachable for
control on port `4003`.

After the LAN scan, if the user has stored an API key, the driver calls the Govee Developer
Cloud API (`list_v1_devices`) and merges any cloud-only devices into the result set. Cloud
devices whose MAC matches a LAN entry are merged in-place; cloud-only devices are added with
`DiscoveryConnectBehavior::Deferred` because they cannot be LAN-controlled without an IP.

```rust
// After the LAN scan completes:
if let Some(api_key) = account_api_key(host).await? {
    match self.cloud_client(api_key)?.list_v1_devices().await {
        Ok(cloud_devices) => merge_cloud_inventory(&mut devices, cloud_devices),
        Err(error) => warn!(error = %error, "Govee cloud inventory failed"),
    }
}
```

The cloud call is best-effort: a failure logs a warning and does not fail the scan.

{% <callout type="tip"> %}
Multicast and broadcast stop at the router, and some access points filter them. Always give
users a config list of addresses to probe directly. New drivers call it `device_ips`.
{% </callout> %}

---

## Pairing

Drivers that need credentials implement `PairingCapability`. Nanoleaf is the reference for a
button press on the device, Govee for a key the user pastes in.

```rust
use hypercolor_driver_support::pairing::{activate_if_requested, disconnect_after_unpair};

#[async_trait::async_trait]
impl PairingCapability for AcmeDriverModule {
    async fn auth_summary(
        &self,
        host: &dyn DriverHost,
        _device: &TrackedDeviceCtx<'_>,
    ) -> Result<Option<DeviceAuthSummary>, DriverError> {
        let stored = host
            .credentials()
            .get_json(DESCRIPTOR.id, "account")
            .await
            .map_err(DriverError::pairing)?;
        let paired = stored.is_some();
        Ok(Some(DeviceAuthSummary {
            state: if paired { DeviceAuthState::Configured } else { DeviceAuthState::Required },
            can_pair: !paired,
            descriptor: (!paired).then(pairing_descriptor),
            last_error: None,
        }))
    }

    async fn pair(
        &self,
        host: &dyn DriverHost,
        device: &TrackedDeviceCtx<'_>,
        request: &PairDeviceRequest,
    ) -> Result<PairDeviceOutcome, DriverError> {
        let Some(api_key) = request.values.get("api_key").filter(|key| !key.trim().is_empty())
        else {
            return Ok(PairDeviceOutcome {
                status: PairDeviceStatus::InvalidInput,
                message: "Acme pairing requires an API key.".into(),
                auth_state: DeviceAuthState::Required,
                activated: false,
            });
        };
        // Prove the credential works before storing it.
        verify_key(api_key).await.map_err(DriverError::pairing)?;
        host.credentials()
            .set_json(DESCRIPTOR.id, "account", serde_json::json!({ "api_key": api_key }))
            .await
            .map_err(DriverError::pairing)?;
        let activated = activate_if_requested(
            host, request.activate_after_pair, device.device_id, DESCRIPTOR.id,
        )
        .await;
        Ok(PairDeviceOutcome {
            status: PairDeviceStatus::Paired,
            message: "API key validated and stored.".into(),
            auth_state: DeviceAuthState::Configured,
            activated,
        })
    }

    async fn clear_credentials(
        &self,
        host: &dyn DriverHost,
        device: &TrackedDeviceCtx<'_>,
    ) -> Result<ClearPairingOutcome, DriverError> {
        host.credentials()
            .remove(DESCRIPTOR.id, "account")
            .await
            .map_err(DriverError::pairing)?;
        let disconnected =
            disconnect_after_unpair(host, device.device_id, DESCRIPTOR.id).await;
        Ok(ClearPairingOutcome {
            message: "Credentials removed.".into(),
            auth_state: DeviceAuthState::Required,
            disconnected,
        })
    }
}
```

The store encrypts what you give it and keeps it apart from other drivers' entries. Keep secrets
out of config, control surfaces, `Debug` output, and logs. If the device takes its token in the
URL, treat the whole URL as a secret, path included, and name the call and the device's address in
errors instead.

A user who has not pressed the button yet is not an error. Return
`PairDeviceStatus::ActionRequired` with a message that says what to do. The web UI offers pairing
only while the state is `Required` or `Error`, so report `Required` whenever the device cannot
work without credentials.

Describe the pairing flow to the UI by returning a `PairingDescriptor` from `auth_summary`.
Its `kind` decides what the user sees: `PairingFlowKind::PhysicalAction` shows the instructions
and one button, and `PairingFlowKind::CredentialsForm` adds the `fields` you list. The strings are
yours, so write them for someone standing in front of the device.

---

## Talking to the device

Packet encoders for DDP, E1.31, Art-Net, and DMX universe math already exist in
`hypercolor-pixel-protocols`. Use them instead of writing another set. Put your own wire format in
`src/protocol.rs` as pure functions, so tests can check bytes without a socket.

Return an `OutputPolicy` that matches what the device can take. The host paces frames, repeats the
last one when you ask with `with_replay_after`, and skips duplicates. Limits the protocol itself
imposes, such as a message budget or a command quota, stay in your driver.

### Bounded HTTP and framing

Every reply from a device is untrusted, so a driver never reads one without a limit. Drivers
that make HTTP calls use `hypercolor_driver_support::http` and do not depend on `reqwest`
directly; `deny.toml` fails CI if one does.

A request cannot go out without a `ReadBudget`, which sets an absolute deadline for the whole
exchange and a byte cap the body is held to as it arrives, whatever `Content-Length` claims.
Choose the cap per endpoint from what that endpoint can legitimately return, and say why in a
comment: one small global cap breaks large inventories. Share a single client in a `LazyLock`
at crate root rather than building one per call:

```rust
use std::sync::LazyLock;
use std::time::Duration;

use hypercolor_driver_support::http::{BoundedHttpClient, BoundedResponse, ReadBudget};

const INFO_TIMEOUT: Duration = Duration::from_secs(5);
/// Largest info reply read. The device serializes it from a 32 KiB buffer.
const INFO_REPLY_BYTES: usize = 128 * 1024;

static HTTP_CLIENT: LazyLock<Result<BoundedHttpClient, String>> =
    LazyLock::new(|| BoundedHttpClient::new().map_err(|e| e.to_string()));

fn http_client() -> anyhow::Result<&'static BoundedHttpClient> {
    HTTP_CLIENT
        .as_ref()
        .map_err(|e| anyhow::anyhow!("HTTP client unavailable: {e}"))
}

async fn fetch_info(url: &str) -> anyhow::Result<serde_json::Value> {
    let info = http_client()?
        .get(url)
        .send(ReadBudget::new(INFO_REPLY_BYTES, INFO_TIMEOUT))
        .await
        .and_then(BoundedResponse::error_for_status)?
        .json()
        .await?;
    Ok(info)
}
```

Protocols that speak delimited lines or frames over TCP use
`hypercolor_driver_support::framing`. `BoundedLines` caps every line and reads on an absolute
deadline; pass the same deadline to every call of a multi-line reply so a slow peer cannot
extend it. `next_after_idle` is for a long-lived connection that may legitimately stay silent:
it waits as long as the peer does, then holds any line the peer starts to a completion bound.

`FramedWriter` owns its stream and drops it when a frame fails, times out, or is abandoned, so
a half-written frame can never be followed by anything. It flushes every frame, which makes it
wrong for serial ports: flushing a tty blocks a runtime thread until the UART drains.

---

## Config and control surfaces

Expose driver-level configuration via `DriverConfigProvider`. The `default_config` method
returns a `DriverConfigEntry::enabled(...)` with a `BTreeMap<String, serde_json::Value>` of
default settings. `validate_config` parses and validates the config on user changes.

Implement `DriverControlProvider` to describe the same settings as typed fields, plus read-only
facts and actions for each device. The helpers in `hypercolor_driver_support::control_surface` and
`control_apply` do most of the work. `hypercolor drivers controls <driver>` and
`hypercolor devices controls <device>` print the result, and the web UI shows a device's editable
fields and actions.

A setting takes effect because the host rebuilds the backend when the driver's config entry
changes, so read config in `build` and do not cache it anywhere else.

`ApplyImpact` (in `hypercolor_types::controls`) tells the user what a change will disturb:

| Variant | Meaning |
|---|---|
| `ApplyImpact::None` | No operational impact |
| `ApplyImpact::Live` | Takes effect immediately, no reconnect |
| `ApplyImpact::DiscoveryRescan` | A fresh discovery scan should run |
| `ApplyImpact::DeviceReconnect` | Only the affected device reconnects |
| `ApplyImpact::BackendRebind` | Backend must be torn down and rebuilt |
| `ApplyImpact::TopologyRebuild` | Topology is rebuilt for the affected devices |
| `ApplyImpact::HardwarePersist` | State is written into the physical hardware |
| `ApplyImpact::Custom(String)` | A driver-defined dynamic impact |

---

## Runtime cache

Implement `DriverRuntimeCacheProvider` if finding a device again after a restart needs more than a
fresh search, for example addresses learned on another subnet. Many drivers do not need it. The `snapshot` method serializes whatever you need into a
`BTreeMap<String, serde_json::Value>`; the host writes it to disk and feeds it back via
`DriverHost::discovery_state().load_cached_json(...)` on the next boot.

Keep the cached data compact. It is a hint about where to look, never proof that a device is
there. Implement `forget_device` as well: when a user forgets a device, remove its entries and
keep every field you do not recognize, or the next start brings the device back.

```rust
#[async_trait::async_trait]
impl DriverRuntimeCacheProvider for AcmeDriverModule {
    async fn snapshot(
        &self,
        host: &dyn DriverHost,
    ) -> anyhow::Result<BTreeMap<String, serde_json::Value>> {
        let tracked = host.discovery_state().tracked_devices(DESCRIPTOR.id).await;
        let probe_ips = collect_probe_ips(&tracked);
        Ok(BTreeMap::from([(
            "probe_ips".into(),
            serde_json::to_value(probe_ips)?,
        )]))
    }
}
```

---

## Registering in the bundle

`hypercolor-driver-builtin` is the list of drivers a build contains. To join it:

1. Add the crate to `[workspace.dependencies]` in the root `Cargo.toml`.
2. In `crates/hypercolor-driver-builtin/Cargo.toml`, add it as an optional dependency, give it a
   feature, and add that feature to `network`:

   ```toml
   acme = ["dep:hypercolor-driver-acme"]
   ```

3. Add one row to `BUILTIN_DRIVERS` in `crates/hypercolor-driver-builtin/src/lib.rs`:

   ```rust
   #[cfg(feature = "acme")]
   BuiltinDriver::new(&hypercolor_driver_acme::DESCRIPTOR, |registry, _| {
       Ok(registry.register(AcmeDriverModule)?)
   }),
   ```

   Registration and the default config entry both read this table. The closure's second argument
   is the credential store, for modules that need it when they are built.

4. Turn the driver off in the browser test fixture, `e2e/harness/browser-config.toml`, so test
   runs never search a real network. A daemon startup test fails until you do:

   ```toml
   [drivers.acme]
   enabled = false
   ```

5. Describe the hardware in `data/drivers/vendors/acme.toml`, then run `just compat` to
   regenerate the [compatibility matrix](@/hardware/compatibility.md). The neighboring files show
   the format.
6. Write a page under `docs/content/hardware/` and link it from
   [Network devices](@/hardware/network-devices.md).

The registry compares `DriverDescriptor::schema_version` with `DRIVER_API_SCHEMA_VERSION`. A
mismatch returns `DriverModuleRegistryError::SchemaVersionMismatch` and stops the daemon from
starting.

---

## Tests

Tests live in `crates/hypercolor-driver-<name>/tests/` and are named after what they cover, such as
`acme_protocol_tests.rs` and `acme_scanner_tests.rs`. A small `#[cfg(test)]` module is fine for
private helpers.

Build a fake device in `tests/support/mod.rs`. Write its replies by hand from the protocol
documentation. A fake that reuses your encoder agrees with your bugs.

Cover at least:

- **The session contract.** Implement `SessionRig` from `hypercolor-driver-conformance` over your
  fake and call `assert_session_contract`. Every driver runs this same test, and it checks
  reconnects, retained sinks, retirement, and leaked tasks.
  `crates/hypercolor-driver-lifx/tests/lifx_session_tests.rs` is a short example.
- **Wire bytes** against examples from the documentation or a capture, not against your decoder.
- **Hostile replies:** truncated, oversized, non-ASCII, and wrong types. None may panic or allocate
  from an unchecked length.
- **Discovery:** duplicate replies, a known device that stays silent, one that answers badly, and
  more replies than you admit.
- **Identity:** the same hardware ID gives the same `DeviceId` at a new address.
- **Config:** `default_config` parses back, and `validate_config` rejects bad values.
- **Pairing:** a missing field returns `PairDeviceStatus::InvalidInput`, and an unpressed button
  returns `ActionRequired`. Neither is an error.

Tests never touch the real network. Bind fakes to loopback on port 0, use `MdnsScope::Loopback` or
no mDNS at all, and use `hypercolor_driver_support::testing::ClosedPort` when you need an address
where nothing listens. `just test-hermeticity-check` catches the common mistakes.

```bash
just test-crate hypercolor-driver-acme
just verify
```

---

## Related pages

- [Network devices](@/hardware/network-devices.md): what users see, with the ports and settings of every driver
- [Adding a driver](@/contributing/adding-a-driver.md): USB, HID, and SMBus drivers in the HAL
- [Render pipeline](@/architecture/render-pipeline.md): where frames come from before they reach a backend
