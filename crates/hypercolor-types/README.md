# hypercolor-types

*Shared data vocabulary for the Hypercolor workspace.*

Every domain structure that crosses a crate boundary lives here. The crate
is intentionally narrow: serializable vocabulary plus the validation and
canonicalization that keep those values coherent, with no I/O or async
runtime. Other workspace crates can depend on it without pulling in
application services.

## Workspace position

**Depends on:** `hypercolor-color`, `chrono`, `serde`, `serde_json`,
`serde_ignored`, `strum`, `thiserror`, and `uuid`. The optional `schema` feature also enables
`utoipa` and schema support in `hypercolor-color`.

**Depended on by:** nearly every workspace crate. The ones that deliberately do
not are leaves that speak their own protocol or nothing at all, such as
`hypercolor-openrgb-sdk`, `hypercolor-pixel-protocols`,
`hypercolor-windows-capture`, `hypercolor-windows-pawnio`, and the
`*-gpu-interop` crates, which speak `hypercolor-gpu-frame`.

## Key types

| Module | What it holds |
|---|---|
| `api` | The single definition of every REST request and response, one submodule per domain, plus `envelope` (`ApiResponse`, `ListResponse`, `PageInfo`, `ApiErrorBody`) |
| `scene` | `Scene`, `Zone`, and its two halves: `ZoneRecord` (what the rig owns) and `ZoneLook` (what a scene shows) |
| `layer` | `SceneLayer`, `LayerSource`, `LayerScope`, `BlendMode` |
| `event` | `HypercolorEvent`, `FrameData`, `ZoneColors`, `SpectrumData`: event bus payloads |
| `device` | `DeviceId`, `DeviceInfo`, `DeviceCapabilities`, `DeviceFamily`, `DeviceState`, and driver descriptors |
| `device_input` | Touches, keys, and buttons that lit hardware reports back |
| `spatial` | `SpatialLayout`, `Output`, `OutputComponent`, `LedTopology`, `NormalizedPosition`, `ZoneShape` |
| `canvas` | `Canvas`, `PublishedSurface`: the RGBA pixel buffer, 640×480 by default |
| `effect` | `EffectMetadata`, `EffectId`, and effect control definitions |
| `control`, `controls` | `control` is the value algebra; `controls` is the document a driver or device publishes (`ControlSurfaceDocument`) |
| `audio`, `media`, `net`, `sensor`, `lighting` | What effects and faces read: spectrum and beats, now playing, throughput, `SystemSnapshot`, and engine state |
| `config`, `config_registry` | `HypercolorConfig` with one submodule per section, and the registry of config keys |
| `session`, `scheduling`, `service` | The neutral vocabulary platform monitors and launchers decode into |
| `host_input`, `key_layout` | Host keyboard and pointer signals, and where each key sits on an LED matrix |
| `display` | `DisplayDescriptor`, `DisplayShape`, `DisplayClass`, `DisplayPixelFormat` |
| `attachment` | `ComponentTemplate`, `ComponentSlot`, `ComponentBinding`, `DeviceComponentProfile` |
| `library`, `asset` | Favorites, presets, playlists, and user media |
| `pairing` | `DeviceAuthState`, `PairingDescriptor`, `PairDeviceRequest`, `PairDeviceOutcome`, `ClearPairingOutcome` |
| `identity`, `portable`, `portable_setup` | Typed ids, device identity that survives cable moves and IP changes, and the backup document |
| `viewport` | `ViewportRect`, `PixelRect`, `FitMode` |

`src/lib.rs` lists the modules. Import from the module that matches the domain you
are working in.

## Changing a Type

These types are wire formats. From 1.0, REST and config changes are additive only
(`docs/content/api/stability.md`), and `tests/fixtures/` holds frozen documents from
earlier releases that must keep loading.

## Feature flags

`schema` enables OpenAPI schema derives for the daemon. Other consumers use
the shared runtime vocabulary without pulling in `utoipa`.

---

Part of [Hypercolor](https://github.com/hyperb1iss/hypercolor), open-source
RGB lighting orchestration for Linux, Windows, and macOS. Licensed under
Apache-2.0.
