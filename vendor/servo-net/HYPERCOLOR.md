# Hypercolor patches to servo-net

This directory vendors `servo-net` 0.9.0, Servo's `components/net` crate,
from crates.io. The files are the published package exactly as
`servo-net-0.9.0.crate` unpacks (checksum
`4e4a81cdfd98a2462d0aa61223048c4a33cced3839b14f63034b988c8173456f`, upstream
commit `d3c09dcb1e33f1106af961a2bb2e9db953b1edf8` per
`.cargo_vcs_info.json`), without its `Cargo.lock` and plus this file. The
root `Cargo.toml` swaps it in through `[patch.crates-io]`. The crate is
excluded from the workspace and keeps upstream's formatting and MPL-2.0
license headers.

The commit that added this directory carries the published crate with no
source edits. Each patch below lands in its own later commit, so
`git log -p -- vendor/servo-net` from that commit on shows every change
against the published crate.

One build setting differs from the published manifest: `Cargo.toml` ends
with a `[lints.rust]` table that allows warnings, because Cargo caps lints
for crates.io dependencies but not for path dependencies.

## Why it is vendored

Effects and web pages come from strangers and run inside the home network.
Servo asks its embedder about every load by URL, and a URL does not say
where a connection goes: a public host name can resolve to a router, and
can resolve differently a moment later. Only the code that opens the
connection knows the address, and Servo gives embedders no say there.

## Patches

### 1. Ask the embedder about every address before connecting to it

Files: `guarded_connect.rs` (new), `lib.rs`, `connector.rs`
(`ServoHttpConnector` and `create_http_client`), `http_loader.rs`
(`HttpState.home_client` and `http_network_fetch`), `resource_thread.rs`,
`websocket_loader.rs`, and `tests/main.rs`.

`servo-net` opens TCP connections in two places, the HTTP connector and the
WebSocket loader, and no other Servo 0.9.0 crate this build enables opens
one. Both now call `guarded_connect::connect`, which resolves the name, asks
the policy set through `set_connection_policy` about each address, and dials
the address it asked about. There is no second lookup to answer
differently. Until a policy is set, every connection is refused.

An owner may let one page reach one host and port at home. So the policy is
told the host and port a connection is for, and whether the page that asked
may use such an answer: `may_reach_home` is asked with the webview of the
request, before the connection opens. The host and port alone would not do.
A connection another page has on its way could arrive just after the owner
answers.

Servo pools HTTP connections by host and port, whoever opened them. Pages
that `may_reach_home` said yes to therefore get a client of their own, and
no other page is ever handed a connection from its pool. That client is
otherwise the same.

The policy can also allow a connection only until something happens, and the
`GuardedStream` around it then fails every read and write, which closes it.
Closing the page would not be enough when an owner takes an answer back:
Servo cannot stop a running script, and one that has a WebSocket goes on
sending. A request that waits for its answer is not cancelled either.

`document_failed` tells the embedder which address kept a webview's main
frame from loading. Servo shows an error page for it and reports the load as
finished.

The connect timeout still follows `network_connection_timeout`. Addresses
are still tried one after another: upstream turned Happy Eyeballs off.

A proxy would hide the real address from the policy, so Hypercolor starts
Servo without one.

### 2. Report the URL a redirect leads to

File: `request_interceptor.rs`.

Servo asks the embedder again at each redirect hop, and passed the URL the
request started with every time. The embedder now sees the URL about to be
fetched, so an effect cannot use a site it may reach as a bridge to one it
may not.

### 3. Finish a page around a frame that may not load

File: `request_interceptor.rs`.

A frame whose load the embedder cancels got no document at all, and the page
around it never finished loading. An effect that embeds a site nobody allowed
never drew, and neither did a web page with a frame for `mailto:` or an app's
own link. Such a frame now gets an error page, as it does when its host does
not answer. Cancelling a main frame's load still leaves the current page in
place.

That needs to know which frame is which. Servo reported a load as the main
frame's whenever its destination was `document`, and a frame inside a page has
that destination too when it navigates by itself or a form targets it. The
check now also asks whether the request's client is nested.

## Checking a new version

After re-vendoring, look for new callers of `TcpStream::connect`,
`UdpSocket`, `lookup_host`, and `HttpConnector` in every `servo-*` crate in
the lockfile. A connection that does not go through `guarded_connect`
escapes the policy. `servo_sandbox_tests` in `hypercolor-core` runs a page
that tries every way out and counts the connections that arrive.

## Removal rule

Drop this directory and the `[patch.crates-io]` entry once a Servo release
lets an embedder approve each address and reports redirect hops. Until then,
bumping Servo means re-vendoring `servo-net` at the new version and
reapplying each patch above in the same change. A patch entry for 0.9.0 does
nothing for any other version, and `scripts/check-vendored-patches.sh` fails
CI when a bump leaves it unused.

`[patch]` only applies to builds of this workspace. A `hypercolor-core`
built against the registry crate would not compile, since it calls
`guarded_connect`; it cannot lose the policy silently.
