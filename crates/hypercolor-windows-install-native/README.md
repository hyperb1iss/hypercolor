# hypercolor-windows-install-native

*The Win32 calls behind the Windows installer, and none of its decisions.*

`hypercolor-install` forbids unsafe code. What it needs from Windows and cannot reach through a
safe binding lives here: processes, service starts, firewall rules, the registry hive, and
security tokens. It is the only consumer.

## Rules

- **Report, don't decide.** A function says what Windows answered. What the answer means for an
  update belongs in `hypercolor-install`, where it runs on any platform against fakes.
- **A process is a PID and its creation time.** Windows reuses PIDs. Every handle is checked
  against both before it is waited on or ended, so an update never kills a stranger.
- **Keep one `ServiceStarts` between waits.** Its service handle remembers which starts were
  reported. A new one reports a running service again.
- **Flush after changing a service or firewall rule.** Windows writes the registry to disk
  lazily, and a service created shortly before a power cut was gone after it.
  `flush_system_hive` closes that gap.
- Every `unsafe` block needs a `SAFETY` comment, or clippy fails.

## Testing

The crate is empty off Windows. The ignored tests change the real service manager and firewall,
so leave them to CI's `Rust Windows Update Service` job, which runs on a machine that is thrown
away.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source RGB
lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
