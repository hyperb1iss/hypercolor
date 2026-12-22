# Sessions and frame delivery

Sources of truth: `crates/hypercolor-driver-support/src/session.rs` and
`crates/hypercolor-driver-api/src/delivery.rs`. Both carry detailed doc comments.

## What the backend holds, what the session holds

| Backend | Session |
|---|---|
| Adopted routes, keyed by `DeviceId` | The socket or stream, sequence numbers, brightness, last known state |
| Parsed config | Tokens for this connection |
| A socket all devices send from, behind `Arc` | A clone of that `Arc` |
| `SessionTable<S>` | Tasks started with `Session::spawn` |

`adopt_device` validates metadata and stores the route. It does no I/O. `connect` opens.

## Lifecycle

A device moves Opening, Open, Closing, and has at most one generation Opening or Open. The table
owns the open, so a connect that times out stops waiting while the open runs on. If nobody wants the
result, the new session closes normally.

Because the open runs on the table's task, its future is `'static`. Clone what it needs into a small
opener struct first. `WizOpener` in `crates/hypercolor-driver-wiz/src/backend.rs` is the pattern:

```rust
async fn connect(&self, id: &DeviceId) -> Result<(), DeviceError> {
    let id = *id;
    self.sessions
        .open(&id, || {
            let addr = self
                .adopted
                .read()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&id)
                .copied();
            let opener = self.opener();
            async move {
                let addr = addr.ok_or(DeviceError::NotAdopted { device_id: id })?;
                opener
                    .open_session(&id, addr)
                    .await
                    .map_err(|error| DeviceError::connection(id, format!("{error:#}")))
            }
        })
        .await
}
```

`let id = *id;` is required. `connect` is handed a borrowed `DeviceId`, and a future that captured
the borrow would not be `'static`. The closure may borrow `self`, because it runs before `open`
returns. The future may not, so the closure copies the address and clones the opener out first. Here
`adopted` is a `std::sync::RwLock<HashMap<DeviceId, SocketAddr>>`, and `open_session` returns
`anyhow::Result<Session<WizSession>>`.

- Probe the device inside the open and compare its identity with the adopted one.
- Use `open_unless(id, keep, open)` when the target can move, so a session on the old address closes
  before the new one starts. WLED and pixel do this.
- If the open fails after it changed the device (login, mode switch, stream start), undo that before
  returning the error. Hue stops the stream it started.

Close runs in this order: revoke, join spawned tasks, settle or cancel admitted I/O, `finish`,
`release`. Each stage has a bound you can override as an associated const:

| Const | Default | Raise it when |
|---|---|---|
| `OPEN` | 30 s | The open awaits blocking native work: `Duration::MAX`, because dropping the wait detaches the work |
| `SETTLE` | 500 ms | One admitted exchange can take longer |
| `CLEANUP` | 1.4 s | `finish` makes HTTP or cloud calls |
| `RELEASE` | 100 ms | Closing the transport can block |

`finish` says goodbye on the wire. Keep it inside `CLEANUP`, and make it safe when the device is
already gone. `release(self)` gives the transport back.

`Session::spawn` tasks are aborted, so each must be safe to stop at any await. A write that must
complete on a shared link stays in the session and stops in `finish`.

## Touching a session from outside

| Need | Use |
|---|---|
| Change a field | `self.sessions.require(id)?.admit().await?.brightness = value` |
| I/O on the session | `SessionSink::transact(async \|session\| ...)` |
| Facts fixed at connect (policy, `DeviceInfo`) | `type Facts`, read with `sessions.facts(id)`; never waits on I/O |

Never hold an `admit()` guard across network I/O. Frames and close both wait on it. For a refresh,
clone the client, drop the guard, do the HTTP call, admit again, and tolerate a session that closed
meanwhile. `connected_device_info` in the Hue backend shows this.

## Connect timeout

`DeviceLifecyclePolicy::default()` is 5 s, inline, with a retry on timeout. Slower handshakes use
`with_connect_timeout` and `with_connect_execution(ConnectExecution::Background)`. Set the timeout
above the sum of your own bounded steps, so your error reaches the user instead of a generic timeout.

## Output policy

`OutputPolicy` is the only place a rate lives. The host paces, keeps the newest frame, replays, and
drops duplicates.

- `from_fps(n)`: 0 means unpaced. Report the same number in `DeviceInfo.capabilities.max_fps`.
- `with_replay_after(d)`: for devices that leave streaming mode when frames stop, and to repair a
  lost datagram. Stay under the device's own timeout.
- `with_copies_before_idle(n)`: for protocols that want identical repeats before going quiet, such
  as E1.31.

If frames cost different numbers of messages, set the policy from the cheapest frame and let the
driver's own budget defer the expensive ones. A fixed worst-case rate made solid colors crawl.

## Settling a frame

`frame.into_parts()` gives the colors and an `Attempt`. `attempt.start()` marks the first transport
I/O and returns a `Transmission`.

| What happened | Settle with |
|---|---|
| Device already shows it | `attempt.skip(SkipReason::Unchanged)` |
| Budget, quota, or another app holds the device | `attempt.skip(SkipReason::Deferred { retry_at })` |
| A newer frame replaced it before I/O | `attempt.skip(SkipReason::Superseded)` |
| Cannot encode it, wrong length | `attempt.reject(error)`, or `reject_transient` if a retry may work |
| Sent | `transmission.written()`, or `written_part(bytes)` |
| Device replied | `transmission.answered(PeerDisposition::Accepted)`, or `Declined` |
| Started, then a newer frame took over, on a device that applies a frame only once all of it arrives | `transmission.superseded()`. Otherwise some LEDs already changed: `written_part(bytes)` |
| Send failed | `transmission.failed(error)`, or `failed_transient` when the session survives |

Byte counts are bytes of the submitted frame, three per LED, not wire bytes. A dropped attempt
reports `Disconnected`, so an early `?` never hangs the host, but it does end the session. Settle on
purpose.

## A lane with its own worker

When a frame needs many paced packets, do not block `submit`. Wrap it in a `MailboxFrame`, hand it to
the worker, and return `Submission::Pending`. The worker calls `claim()` when it starts; an incoming
newer frame calls `supersede()` on the waiting one. `DeviceSender` in
`crates/hypercolor-driver-lifx/src/backend.rs` and the budget in `pacer.rs` beside it are the model:

- Charge the budget per datagram as it is sent, not per frame.
- Start a frame only when its first datagram fits.
- Finish every frame you start.

`Readiness::Deferred` lets the host ask before it offers.

## Displays

A device with a screen returns a `DeviceDisplaySink` from `display_sink`, with its own
acknowledgements (`DeviceDeliveryAck`). Payloads can take long enough to starve lighting, so keep the
two lanes separate.
