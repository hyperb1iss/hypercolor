# What each gate proves

The `justfile` is the list. This page is about what a green result does not mean.

## `just verify`

The project's rule checks, formatting, Clippy, the workspace tests, and the
allocation contracts. The rule checks are quick, and each names the file it objects
to:

| Recipe | Fails when |
| --- | --- |
| `oss-boundary-check-strict` | Private product, company, or account details appear in this public repository |
| `api-doc-route-check` | A current document advertises a removed API route |
| `macos-gpu-only-check` | macOS screen capture gains a path that is not native |
| `platform-cfg-budget-check` | More files in `core` or the daemon branch on the operating system. Move the code to a platform crate. Never raise the budget |
| `test-hermeticity-check` | A test asks for the real machine. Use `HostPorts::isolated` |

It does not cover:

- **`hypercolor-ui`**, except its formatting.
- **TypeScript, Python, or the docs site.**
- **Generated files**: the REST reference, the Python client, the WebSocket manifest,
  and the compatibility matrix.
- **Licenses and advisories.** That is `just deny`.
- **Raw HTML in the UI, and vendored patches.** CI runs
  `scripts/check-ui-html-sinks.sh` and `just vendored-patches-check`.
- **Other operating systems.** Code behind `cfg(target_os)` for another system is not
  even compiled. Say so, and let CI build it.

## The other gates

| Gate | Watch for |
| --- | --- |
| `just ui-test` | Runs natively. Tests gated on `wasm32` do not run here or in CI |
| `just ui-build` | Proves that it compiles, not that it looks right |
| `just effects-build` | Does not check types. `just sdk-check` does |
| `cd sdk && bun test` | CI runs it, and no recipe does |
| `just python-verify` | Does not check the generated client. `just python-generate-check` does, and it builds the daemon |
| `just compat-check` | Fails until you run `just compat` after a change to a vendor file |
| `just docs-build` | Checks internal links. `cd docs && zola check` also fetches external ones. CI pins its Zola version in `ci.yml`, and an older one can refuse a page yours accepts. Write heading IDs as `{ #id }`: without the spaces, CI reads a comment that never ends |
| `just e2e-build-cpu` | Leaves Servo out, so it proves nothing about HTML effects. `just e2e-build` includes it |
| `just e2e` | Needs `just e2e-build` first. It does not rebuild, so a stale binary passes |
| `just test-one PATTERN` | Matches test function names. A pattern that matches nothing passes |

Pipes hide failures. `just verify | tail` exits with the status of `tail`. Write the
output to a file, and check the exit status of the gate itself.

## When the daemon tests hang

`just test`, and so `just verify`, runs the daemon's tests in parallel. On some
machines with a real GPU, the ones that use it deadlock: every test thread waits, no
CPU is used, and nothing is printed. CI avoids it by running that crate on one
thread. Do the same:

```bash
./scripts/cargo-cache-build.sh cargo test --workspace --exclude hypercolor-daemon
just test-crate hypercolor-daemon -- --test-threads=1
just alloc-contracts
```

Together these cover what `just test` and `just alloc-contracts` do. Run the rest of
the `verify` recipes by name, and say in your report that you split the gate and why.

## Which tests to write

`tests/{feature}_tests.rs` for public behavior. A small `#[cfg(test)]` module is fine
for private internals. A new driver needs an entry in the e2e config as well, and the
daemon's startup tests fail until it has one.
