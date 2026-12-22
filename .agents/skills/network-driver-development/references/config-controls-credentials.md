# Config, controls, credentials, HTTP

## Config

- `DriverConfigProvider::default_config` returns `DriverConfigEntry::enabled(settings)`. Leave
  secrets and unset options out of the map.
- `validate_config` parses the same struct the backend uses, checks ranges, and runs
  `hypercolor_driver_support::network::validate_ip` on addresses. It rejects loopback, multicast,
  link-local, broadcast, and unspecified. Canonicalize IPv4-mapped IPv6 before checking.
- Put `#[serde(default)]` on the struct. Config keys are covered by the 1.x stability promise:
  add keys, never rename or remove them.
- Conventional names: `device_ips`, `broadcast_discovery` or `multicast_discovery`, `max_fps`.
- When a driver's entry changes, `crates/hypercolor-daemon/src/network/reconcile.rs` rebuilds the
  backend, disconnects its devices, and scans again. So read config in `build` and keep no other
  copy. Hand edits to `hypercolor.toml` are not watched; they need a restart.

## Control surfaces

`DriverControlProvider` describes driver settings, device facts, and actions. Build documents with
`support::control_surface` and apply changes with `support::control_apply::{validate_control_changes,
apply_driver_value_changes}`. `hypercolor-driver-wiz/src/lib.rs` is the short version.

| Field | `ApplyImpact` |
|---|---|
| Address lists, broadcast or multicast switches | `DiscoveryRescan` |
| Frame rate, protocol, anything `build` reads | `BackendRebind` |
| Actions that re-read topology | `DeviceReconnect`, through `control_host().lifecycle().reconnect_device` |

- The impact is a label for the user. It does not make the change happen. Saving the config does.
- The web UI shows only device-level fields that can be edited, plus actions. Driver-level settings
  and read-only facts appear in `hypercolor drivers controls` and `hypercolor devices controls`. Do
  not write docs that send users to a settings panel that does not exist.
- Give a disruptive action an `ActionConfirmation`. The CLI then needs `--yes`.
- Expose what support needs as read-only values: address, model, firmware, LED count, max FPS, stream
  mode, and why the driver is holding back.
- A device-level value saved with `save_device_values` has no effect until the backend loads it.
  Test the packet, not the saved value.

## Credentials

- `host.credentials()` offers `get_json`, `set_json`, and `remove`, scoped by driver ID and encrypted
  on disk. A backend that needs credentials takes an `Arc<CredentialStore>` through its row in
  `BUILTIN_DRIVERS`.
- Validate a credential against the device or service before storing it.
- Key it by hardware identity, with the address as a fallback key only if the identity is unknown at
  pairing time.
- `PairDeviceStatus::ActionRequired` for "press the button", `InvalidInput` for a missing field.
  `Err` is for real failures.
- Finish `pair` with `activate_if_requested` and `clear_credentials` with `disconnect_after_unpair`.
- The web UI offers pairing only in the `Required` and `Error` states, and `hypercolor devices pair`
  sends no form values. A `CredentialsForm` on a device that reports `Open` cannot be reached from
  either.

## Redaction

- Secrets never go in metadata, control values, `default_config`, error text, or a derived `Debug`.
- If a token is part of the URL, build that URL in one type and log only the path. See
  `AuthenticatedApi` in `hypercolor-driver-nanoleaf`, and `src/token_log_tests.rs` beside it.
- `HttpError` never contains the URL. Do not add it back with `context`.

## HTTP

- `BoundedHttpClient` with a `ReadBudget::new(max_bytes, timeout)` per request. Size the cap from the
  largest legitimate reply of that endpoint, and say where the number comes from in a comment.
- Send tokens only with `no_redirects()`. A redirect would forward them to another host.
- `no_proxy()` for LAN devices, so a system proxy does not swallow them.
- `accept_invalid_certs()` only for devices that can only be self-signed, with that reason beside it.
- `BoundedRequest::subscribe` for server-sent events.
- Check that counts in the reply match the payload before building topology from them.

## Streams

- `BoundedLines::next(deadline)` with one deadline for a whole multi-line reply. Use
  `next_after_idle` for a connection that may stay silent.
- `FramedWriter` drops the stream when a frame fails or is abandoned, because a partial line cannot
  resume. It flushes each frame, so do not use it on serial ports.
