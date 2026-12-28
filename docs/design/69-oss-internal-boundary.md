# Public Repository Boundary

**Status:** Enforced. `scripts/check-oss-boundary.sh --strict` runs in
`just verify` and on every pull request.

Everything here is public: the code, the docs, every commit message, every pull
request, and the release notes. This page says what belongs in that record and
what does not.

## What belongs here

- The local render pipeline, device lifecycle, scenes, profiles, local config,
  SDK, effect authoring, the REST, WebSocket, and MCP APIs, and the drivers.
- The seams other builds extend: extension traits, route mounting, CLI command
  registration, and config migration hooks.
- Vendor cloud integrations that public hardware support needs. Govee Cloud is
  one.

## Downstream builds

A closed or custom build composes these crates through their seams. The
dependency runs one way:

```text
downstream build -> this repository
```

Nothing here may depend on a downstream repository, a private crate, a
commercial service, or private build tooling. When a feature belongs only to
such a build, add the seam and leave the feature out. Name the seam for what it
does, not for the product that uses it, and describe it so that anyone could
build against it.

## What stays out

- **Private products:** their names, plans, prices, endpoints, crates, and
  roadmaps.
- **The company:** its legal entity, registration numbers, identity checks, and
  contacts. The license, the package metadata, and the publisher name on a
  signed build are public already and stay as they are.
- **Accounts and money:** account and resource names, subscription tiers, what a
  service costs us, and where credentials are kept.

A release document says which variables and secrets a job reads, what they mean,
and how to check them. Setting up the accounts behind them is the owner's work
and is documented privately. A maintainer of a fork has the vendor's own guide.

## The guard

The guard knows a list of markers and fails when one appears in the tree. It
looks for specific markers, never for generic words such as `cloud`, so it can't
judge a new sentence. Whoever writes or reviews a change does that, and the
commit message and the pull request are part of the change.
