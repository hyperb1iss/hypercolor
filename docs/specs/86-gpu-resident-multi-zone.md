# 86 -- GPU-Resident Multi-Zone Scenes

> A scene with more than one LED zone leaves the GPU today. Unless every
> zone's layout samples Nearest with Clamp, each zone asks SparkleFlinger for
> a CPU canvas, GPU producer frames (Servo, media) reach the CPU only through
> one compositor-wide readback latch, and depending on frame timing a zone
> gets nothing (black) or another zone's pixels. On a rig with display faces
> the result is every LED black and the render loop at its 10 fps floor. This
> spec finishes what Spec 64 §12.5 deferred: each zone composes into its own
> retained GPU texture, LEDs are sampled per zone on the GPU from that
> texture with that zone's own plan, and the scene canvas and zone previews
> become GPU outputs built for the people looking at them.

**Status:** rev 5. Phase 1 core implemented; §11 records what shipped, where the implementation departs from rev 4, and what remains.
**Crates:** `hypercolor-daemon` (render zones, frame sampling, frame publication, SparkleFlinger GPU compositor and sampler), `hypercolor-core` (spatial plan identity)
**Amends:** Spec 64 §12.1 and §12.5 (per-group sampling moves to the GPU), Spec 48 §4.2 (multi-group preview derivation)
**Author:** Nova
**Date:** 2026-10-18

---

## Table of Contents

0. [Goals, non-goals, doctrine](#0-goals-non-goals-doctrine)
1. [Evidence](#1-evidence)
2. [Per-zone retained textures](#2-per-zone-retained-textures)
3. [Per-zone LED sampling](#3-per-zone-led-sampling)
4. [Transitions, retention, and unassigned outputs](#4-transitions-retention-and-unassigned-outputs)
5. [Scene canvas and zone previews](#5-scene-canvas-and-zone-previews)
6. [Unsupported plans and the CPU path](#6-unsupported-plans-and-the-cpu-path)
7. [Telemetry](#7-telemetry)
8. [Phases and acceptance](#8-phases-and-acceptance)
9. [Open questions](#9-open-questions)
10. [Review history](#10-review-history)
11. [Implementation status](#11-implementation-status)

---

## 0. Goals, non-goals, doctrine

### Goals

- A scene with any number of LED zones, each running any mix of HTML, media,
  screen, web viewport, and native layers, renders at the same tier a
  single-zone scene does.
- Every zone's LEDs are sampled from that zone's own composed pixels with
  that zone's own sampling plan, so overlapping zones never read each other
  (Spec 64 §2.3 stays fixed on the GPU, where it is broken today).
- LED output reads back only sampled LED colors, never a whole image (Spec 48
  §4.1 hard residency rules).
- Display faces, the UI scene preview, Studio's per-zone previews, and
  `GET /api/v1/canvas/frame` keep receiving frames at their current cadences.

### Non-goals

- Per-zone frame rates. Zones share the render-loop tier (Spec 64 §12.5).
- Changing zone authoring, the REST surface, or the scene document format.

### Doctrine

1. **The zone texture is the source of truth for that zone's LEDs.** The
   scene canvas is derived from zone textures for people to look at. It never
   feeds LED output.
2. **No CPU materialization of GPU producer frames.** A GPU frame that cannot
   be sampled on the GPU reuses retained output or produces an explicit,
   reported fallback. It is never read back as a whole image and it is never
   silently cleared to black. Preview transports read back only their
   transport-sized payload, as the scene preview does today.
3. **CPU-backed work that works today keeps working.** A zone whose frames
   are already CPU canvases may still compose and sample on the CPU when the
   GPU cannot take its plan.
4. **Performance baselines are product contracts.** Nothing here lowers a
   tier, cadence, resolution, or preview rate to make the multi-zone path fit.

---

## 1. Evidence

Reproduced live on 2026-10-18 on the owner's rig (daemon built from OSS
`b02ec3db7`): an O11D layout with a 640x630 canvas and bilinear sampling, a
Default zone of 61 outputs running Bubble Garden (HTML), and five display-face
zones (Push 2, iCUE LINK LCD, three Lian Li TL LCDs). Adding one custom zone
through `POST /api/v1/scene/zones`, with either Touch Ripple alone or Bubble
Garden plus Touch Ripple in `screen` blend, turned every LED black, made
`GET /api/v1/canvas/frame` return an all-black image, and dropped the render
loop to `tier=10fps (minimal)`. Deleting the zone restored Bubble Garden and
the loop climbed back to 60 fps. The Studio zone-layout preview bug from
2026-09-06 (one zone whose canvas differed from the scene) is the same
failure reached another way.

### 1.1 Why it goes black

1. `render_zones/scene_assembly.rs` takes the GPU projected path only when
   every zone passes `projection_supports_composition`
   (`render_zones/projection.rs:141`), which requires an affine output with
   `SamplingMode::Nearest` and `EdgeBehavior::Clamp`. Bilinear layouts fail
   it, and `reconcile.rs:357` then also withholds the per-zone GPU textures.
   The rule exists for CPU and GPU parity: the GPU target-space fetch rounds
   to the nearest texel (`blend.wgsl`), while the CPU raster applies each
   output's sampling mode (`projection.rs:353-358`).
2. The fallback composes each zone through `SparkleFlinger::compose_for_outputs`
   with `requires_cpu_sampling_canvas = true` (`render_pass.rs:136-149`).
   For keyless plans (GPU producer frames) the only CPU canvas source is
   `latch_sampling_surface_readback`
   (`sparkleflinger/gpu/compositor/sampling_state.rs:197-232`): one latch per
   compositor, keyed only by width and height, at most one readback in
   flight, returning whatever an earlier compose staged.
3. Outcomes depend on timing. Scene zones compose back to back, so a second
   equal-size zone can resolve the first zone's readback and receive its
   pixels. Any surface size change on the main compositor clears the latch
   (`gpu/compositor/bypass.rs:57-63`); display zones that compose through it
   at their own sizes (`render_pass.rs:78-86`) do that, though display
   passthrough and retained-frame paths do not. When the latch is empty,
   `composed_frame_to_producer_frame` falls back to a `GpuTexture`,
   `copy_producer_frame_to_canvas` refuses it
   (`render_zones/frame_helpers.rs:322-333`), and the zone target is cleared
   (`render_pass.rs:198-205`). `gpu_readback_failed` stays false, so nothing
   reports the loss.
4. Every materialized zone costs a whole-canvas readback, a surface copy, and
   a canvas clone, then the scene costs a CPU projection raster and a
   re-upload; size swaps also reallocate readback buffers. Live FPS
   attribution was not measured, but this is the only path that changed when
   the tier fell.

### 1.2 What the GPU projected path gets wrong today

When the Nearest gate passes, LEDs are sampled from the composited scene
through `combined_led_spatial_engine` (`scene_assembly.rs:85-106`). That
reintroduces the Spec 64 §2.3 overlap hazard (where two zones' outputs
overlap in scene space, the later zone's pixels win for both). It resolves
outputs that carry no sampling mode against the combined layout's Bilinear
default instead of their own zone's default (`sampler/mod.rs:127`). And
LED-space scene transitions are skipped because the strategy is not
`PreSampled` (`frame_sampling.rs:442-445`).

### 1.3 What already exists

- Each zone's composed output can already live in its own persistent texture:
  `GpuProjectionSnapshot` per zone (`sparkleflinger/gpu/projected.rs:108-155`),
  refreshed by `stabilize_projected_zone_frame` (`gpu/snapshot.rs:40-89`),
  which bumps a `content_generation` on every call.
- The GPU sampler already concatenates several zones' points with
  `GpuZoneRange` segments (`sparkleflinger/gpu_sampling.rs:407-472`),
  supports Nearest, Bilinear, and AreaAverage plus every edge behavior, and
  reads back 4 bytes per LED. `sample_texture_into` accepts any texture view
  (`gpu_sampling.rs:873`).
- The compositor already keeps surface sets per size
  (`gpu/compositor/bypass.rs:49`), but switching size clears output,
  preview, composition, and sample state (`bypass.rs:61`).

Three things stop the sampler from reading K zone textures per frame: bind
groups are cached by `GpuSampleSource { Front, Back, Diagnostic }` rather
than by texture (`gpu_sampling.rs:1126-1141`, `gpu_area_sat.rs:318-328`), so
a new view under an old key samples the stale texture; one params uniform
serves every pass (`gpu_sampling.rs:475-497`); and the reconcile gate in
§1.1 item 1.

---

## 2. Per-zone retained textures

Whenever SparkleFlinger supports GPU output frames, reconcile emits a
`ProjectedZoneTextureRequirement` for every scene-contributing zone, sized to
that zone's own `layout.canvas_width` and `layout.canvas_height`. GPU-composed
zones sample from it; CPU-composed zones (§6) use it only as their scene
projection source. Projection eligibility no longer gates the textures.

### 2.1 Composition key

Each zone carries a composition key: the ordered list of its enabled layers'
producer frame identity together with every evaluated composition input the
compositor applies to that layer (blend, opacity, transform, and the
`LayerAdjust` color adjustments after binding evaluation,
`binding_eval.rs:45`, `:129`). These are the same inputs the CPU replay key
already hashes (`sparkleflinger/gpu/source/copy.rs:426`); the zone key
extends that key to GPU frames. Producer frame identity is the texture
storage id plus producer frame number for GPU frames and the CPU replay key
for canvases.

The key also covers the target: the zone's canvas extent. Each snapshot
records the key of the content it actually holds (`content_key`, `None` when
the snapshot is new, replaced on a resize, or holds content of unknown
origin). Every skip or upload decision compares the zone's current key with
the snapshot's `content_key`, never with the previous frame's key:

- When every layer has an identity and the current key equals the snapshot's
  `content_key`, the zone skips composition and stabilization, and its
  snapshot keeps its `content_generation`. A retained Servo frame
  (`hypercolor-core/src/effect/servo/renderer.rs:218`) under unchanging
  parameters therefore costs nothing downstream, the way it already costs
  nothing on the single-zone path through `layer_reuses_current_output_texture`.
- When any layer lacks an identity (an owned canvas has no replay key,
  `copy.rs:393`, `:409`, which includes screen-region layers), the zone is
  uncacheable that frame: it composes, stabilizes, and advances its
  generation, and the snapshot's `content_key` becomes `None`. Absent
  identities never compare equal.
- Otherwise the zone composes and stabilizes, the generation advances, and
  the snapshot's `content_key` becomes the current key.

### 2.2 Zones without a frame

A zone can reach a frame with nothing to compose, and the two causes differ:

- **No enabled layers** (the stack is empty, or every layer is disabled or
  was removed). The zone is inactive and stops contributing to the scene
  (`zone_contributes_to_scene_canvas`, `render_zones/zone_state.rs:10-14`),
  exactly as today: it has no sampling source, and its outputs follow the
  existing inactive-zone and `UnassignedBehavior` rules. This spec does not
  change that behavior.
- **Enabled layers, none ready** (every layer returned `Pending`, so
  `render_zone_frame` returns `None`, `layer_rendering.rs:196`, `:414`).
  A zone with an initialized snapshot keeps it, unchanged, and keeps its
  generation, so its LEDs hold their last colors. A zone with no initialized
  snapshot (a cold start) contributes no `Gpu` source that frame: its LEDs
  hold their last published colors when the published frame carries them
  with a matching shape, and are black otherwise, the same rule §6 uses. A
  scene composed on the CPU holds its LEDs the same way. An effect applied to
  a settled scene therefore leaves the lights as they are until its page
  draws. The scene canvas shows black for such a zone, never the picture of
  the effect before, so no preview or captured cover shows one effect as
  another.
  Spec 85's hold-then-swap governs what a loading layer shows once it does
  produce frames.

### 2.3 Lifetime

Snapshots are written only by stabilization (or the upload in §6) and read only by passes queued
in the same frame (sampling, scene projection, zone preview scaling), and the
wgpu queue executes submissions in order. No consumer holds a zone snapshot
across frames: per-frame sampling sets are dropped once dispatched (a pending
readback holds only its buffer), and retained results store sampled colors,
not textures (§4.2). The existing snapshot lease needs no new enforcement for
this design.

---

## 3. Per-zone LED sampling

### 3.1 Strategy

`LedSamplingStrategy` gains one variant, built fresh every frame:

```rust
SparkleFlingerZones(Arc<ZoneSamplingSet>)

struct ZoneSamplingSet {
    // Scene-contributing LED zones in scene zone order.
    zones: Vec<ZoneSampling>,
    // Union layout, used only to shape and route ZoneColors.
    combined_layout: Arc<SpatialLayout>,
}

struct ZoneSampling {
    zone_id: ZoneId,
    engine: SpatialEngine, // the zone's own engine and prepared plan
    source: ZoneSampleSource,
}

enum ZoneSampleSource {
    // GPU-admitted plan over the zone's snapshot.
    Gpu { texture: GpuTextureFrame, content_key: (u64, u64) },
    // CPU-backed zone whose plan the GPU cannot take (§6).
    Cpu { canvas: Canvas },
    // GPU-backed zone whose plan the GPU cannot take (§6).
    Unsupported { reason: GpuSamplingRefusal },
}
```

The multi-zone branch of `render_scene` returns this variant whenever the
backend supports GPU output frames. The single-zone fast path keeps
`SparkleFlinger(SpatialEngine)` except during the transitions in §4.1.
`combined_led_spatial_engine` leaves the LED path entirely, as Spec 64 §12.1
always intended.

### 3.2 Dispatch

One encoder, one submit, one readback per frame for all `Gpu` sources:

- The points buffer holds every `Gpu` zone's points, concatenated in zone
  order.
- One compute pass per zone texture. Each pass binds its zone's texture and
  reads its parameters through a dynamic offset into one params buffer, with
  the existing `_pad` field carrying the pass's `point_offset`
  (`sample.wgsl:33-38`). Passes write disjoint ranges of one output buffer.
- Area-average zones need a summed-area table per sampled texture: one SAT
  buffer per distinct texture size, rebuilt in each pass that needs it.
- One copy of the whole output and one `map_async`, through the existing
  three-slot readback ring and its pending, stale, and saturated handling.

`Cpu` sources sample with their own engine on the CPU (`sample_append_into_at`).
`Unsupported` sources take §6's behavior. The final `ZoneColors` are
assembled in zone order across all three kinds, which matches the CPU
per-zone path (`render_zones/scene_output.rs:28-46`), so device routing is
unchanged.

### 3.3 Caching and freshness

- Bind groups are keyed by `(texture storage id, SAT buffer id)`, not by
  `GpuSampleSource`, and survive main-compositor surface switches; entries
  retire when their snapshot is released.
- The plan key becomes an ordered key over every constituent engine: each
  engine's process-unique id plus its plan generation, in zone order. Today
  the key is `(pointer, length, generation)` built from the first output's
  generation (`gpu_sampling.rs:390`, `:1320`), every fresh engine starts at
  generation 1 (`hypercolor-core/src/spatial/mod.rs:219`), and uploaded
  points are reused on a key match (`gpu_sampling.rs:1118`), so a reused
  allocation or a change in a later zone could reuse stale points.
- The cached-result key is `(content digest, plan key)`, where the digest
  hashes every `Gpu` zone's `(storage_id, content_generation)` in order. With
  §2.1, an unchanged scene is a cache hit.

### 3.4 Consumption

`resolve_led_sampling` treats `SparkleFlingerZones` like `SparkleFlinger` for
deferral, stale retry, saturation, held-frame reuse, and zone-shape
signatures, with the shape signature computed over every zone in the set.
Pending GPU sampling state is owned by the sampler, not the compositor's
surface state, so a display zone switching the compositor's size mid-frame
cannot discard it. The strategy does not force full composition of the
primary plan (`frame_sampling.rs:43-45`): LED output no longer depends on the
composed scene, so the scene composes only when a consumer in §5 asks.

---

## 4. Transitions, retention, and unassigned outputs

### 4.1 Scene transitions

Every scene transition blends on the LEDs, in the router
(`hypercolor-core/src/device/manager/scene_fade.rs`): each physical LED moves
from the color it showed when the transition began to the one the incoming
scene gives it. The router is the one place that knows which LED an output
drives, so it does not matter what either scene calls its outputs. The same
LEDs under another output id cross from color to color, and where two ranges
only overlap, the incoming output drives the LEDs it has and the rest of the
outgoing one fades out beside it. An LED's zone brightness fades with its
color, and each color has the share of the light it gives at that point, so
none shows brighter than its own scene did. A transition that interrupts
another starts from the mix on the LEDs, and one that resumes after a static
frame, such as the off color, from that. An LED nothing has written yet has no
color to fade from, so the first scene a daemon shows is there at once.

**The clock.** A transition holds at progress 0, where every LED, screen, and
preview shows the outgoing scene exactly, until the incoming scene has colors,
and then runs its full duration (`render_thread/scene_state.rs`). A cut waits
for nothing. Samples still in flight when a transition starts are dropped: the
two scenes can share a sampling plan, and a late readback of the outgoing one
would pass for the incoming scene's colors.

A scene has colors once no layer that draws in it is still loading and the LED
sample of that content has landed, so a scene fades in whole instead of zone by
zone or layer by layer. Whether a layer is loading is decided where it renders
and reported as its `LayerHealth` (`render_zones/layer_rendering.rs`). An HTML
effect has nothing to draw until its page's first frame: its renderer returns
`Pending` and there is no placeholder. What another layer draws meanwhile, such
as the page a web viewport showed before, is a stand-in, not content:

| Layer | Loading while | Not waited for when |
| --- | --- | --- |
| Effect, web viewport | its renderer is warming (`EffectRenderer::is_warming`) or returns `Pending` | it is not installed, or its page failed or has an address it refuses |
| Screen region, screen-reactive effect | capture is starting | capture is off, not allowed, or failed |
| Media | it is not loaded, or a live stream has no frame | it is missing or failed |
| Color fill | never | |

A disabled or dormant layer, or one at no opacity, draws nothing and is not
waited for. The black or screen frame of a frame that renders no zone, an idle
frame or a failed render, counts as colors.

While the fade waits, and while a live edit loads a layer again partway
through, the LEDs of a zone with a loading layer hold the zone's last own
colors instead of sampling its stand-in. The wait is at most two seconds. Past
it the fade runs toward what the scene shows without the late layer, black
where that is nothing, so a page that never loads cannot freeze the lights. A
page that draws after that shows from its first frame, at the point the fade
has reached.

**The target.** LEDs sample the incoming scene's own frames and never the
composed crossfade, whose base is a picture with overlap baked in. A zone set
samples its textures, and a single-zone scene its one frame: a texture as a
one-zone `SparkleFlingerZones`, pixels already on the CPU on the CPU. An LED
the incoming scene does not drive takes what its policy gives an unassigned
output (§4.3): black under `Off`, the color it shows under `Hold`. Under
`Fallback` it does not fade. It holds with the rest, and shows the followed
zone outright from the first color other than black that the zone gives it
once the fade moves. While the zone gives it only black, it fades to that.

**The scope.** A transition plan says which part of the rig it moves
(`TransitionScope`, `hypercolor-core/src/scene/transition.rs`): the whole rig,
or the zones whose owning scene changes and, when the scene that speaks for the
rig changes too, whatever belongs to no zone. Everything else shows exactly
what it would with no transition running, while the clock waits as much as
while it runs.

- The router decides by the LED, from the output that wrote it last, so a
  device two zones share fades only where it should. An LED of a zone in the
  scope that renders nothing is written as an unassigned output or not at all;
  it still belongs to its zone, and fades out.
- An unassigned output takes part with the rig, or with the zone it follows
  under `Fallback`: that zone's picture is what it shows.
- The clock waits for layers and samples of the zones in the scope alone, and
  only those zones hold their LEDs while they load.
- LED samples in flight at the switch are kept when the transition leaves a
  zone out. The zones left out take their colors from them, and nothing else
  does. A switch without a fade keeps them the same way. A lone zone that is
  left out is sampled from a texture even when its pixels are on the CPU,
  because a sample taken on the CPU would reach its LEDs a frame sooner than
  the ones before and after the transition.
- The plan lists every zone whose last change of hands was a fade
  (`TransitionPlan::fades`), the ones earlier plans brought included. The clock
  moves those it has not finished, so a transition that interrupts another
  takes over what the other was still moving, and one that came and went
  between two frames is not lost.
- A zone that changes hands without a fade is off that list, whichever plan
  brought it, and shows its own colors from the next sample. So does whatever
  belongs to no zone when it is the primary zone. The rest of the fade goes on.

**The published frame** shows the same fade by output id
(`render_thread/led_transition.rs`). The scene's own latest colors are kept
beside it: the router is sent them, and a frame with nothing fresh to sample
holds them and not the blend, so a fade never turns back while a live edit of
the incoming scene loads. An output that is cut out of the fade holds what it
shows until it is sampled, never the colors it was on its way to. An output
only the outgoing scene has is not in the published frame.

The preview's canvas crossfade starts from the last picture of the outgoing
scene. A scene kept on the GPU composes that picture only for frames that
read it (§5.1), so the base is the picture the last such frame composed of
the same scene, which a watched scene composed at most one preview interval
before the transition; a scene nothing watched has none, and its crossfade
starts from the incoming scene's own first frame. When the transition leaves
part of the picture alone, the canvas is the live one, and the old picture
fades out over it in the boxes of the outputs that change hands. Where boxes
overlap, the zone on top decides, each pixel fades once, and old pixels of a
zone that goes on are never shown. LEDs never read it.

### 4.2 Retained scenes

A successful multi-zone frame retains its sampled `ZoneColors` and layout as
`RetainedLedSamplingStrategy::PreSampled` (`render_zones/scene_retention.rs`),
never the sampling set. `reuse_last_good_scene` (`scene_assembly.rs:74-84`)
and the render-error path (`frame_composer.rs:468`) resume from those colors
as `RetainedPreSampled`, so no retained result re-samples a snapshot that has
moved on.

Resuming must publish the retained colors. Today the resolver captures
`RetainedPreSampled` colors and then, outside a transition, converts the
strategy to `ReusePublished` (`frame_sampling.rs:452`, `:834`), which is
correct only when the published frame already holds those colors. The
conversion becomes conditional: it applies when the published frame's shape
and colors equal the retained ones, and otherwise the retained colors are
written as the frame's output.

### 4.3 Unassigned outputs

`Off` and `Hold` do not read zone pixels. Under `Hold` a device no output
drives is not written, and on one that is, the LEDs no output drives keep the
colors they show.
`UnassignedBehavior::Fallback(zone)` today samples unassigned outputs from
`render_stage.zone_canvases`, which are CPU canvases
(`unassigned_output.rs:52`, `:100`; `frame_executor.rs:594-599`). For a GPU
zone, the synthesized fallback outputs are appended to the target zone's
`Gpu` plan as an extra `GpuZoneRange` against that zone's snapshot, and their
colors join the frame's readback. For a `Cpu` zone the existing path stays.

Synthesized outputs carry no sampling override
(`hypercolor-core/src/device/manager/routing.rs:472`), so they inherit the
layout default (`hypercolor-core/src/spatial/sampler/mod.rs:124`), which may
be a mode the GPU refuses even when every assigned output overrides to one it
accepts. Fallback ranges are therefore admitted on their own, and where a
refused range samples depends on where the zone's content lives, not on how
its assigned outputs sample:

- A CPU-backed zone (every layer produces CPU canvases) with any refused
  range, assigned or fallback, becomes a `Cpu` source: it composes and
  samples on the CPU, which is today's working path for that content.
- A GPU-backed zone keeps its assigned outputs on the GPU, and a refused
  fallback range takes the §6 hold-or-black rule for those outputs only, with
  the same health and diagnose reporting.

---

## 5. Scene canvas and zone previews

### 5.1 Scene canvas

The scene canvas is composed on the GPU from zone snapshots with the existing
projection layers (`projection.rs:207-254`, one layer per output over the
opaque black base) whenever a consumer requests it: a preview receiver, a
display face that blends the scene, or a canvas capture. The primary
composition plan, including active transitions, runs over it exactly as
today, so display backdrops see transitions. It never feeds LED output, so
admission drops the sampling-mode and edge-behavior requirements. No zone's
layout refuses it either. Each output projects through its affine placement,
and an output without one (no extent, or a non-finite one) projects nothing,
the way the CPU reconstruction skips it. A zone with no outputs, such as one
Studio has just created, projects nothing at all. Neither keeps the other
zones off the GPU projection. The memberless zone still renders, keeps its
snapshot, and publishes its zone preview (§5.2).

Projection layers land in two strata. Every LED output's layer comes first,
in zone order, so overlapping LED outputs keep zone-order overwrite, which
Spec 64 calls a harmless detail of a preview image. Every display output's
layer comes after all of them, also in zone order, so overlapping display
outputs keep zone order among themselves. A display output is one that
`is_led_sampled_zone` rejects, the same test the LED sampler and device
routing use. Display boxes are not preview detail: a display whose zone has
no face layers shows its slice of the scene canvas as its backdrop, so its
box puts the scene canvas on hardware. Under plain zone order, an LED output
from a later zone that overlapped a display's box painted that zone's effect
onto the physical display (a custom zone's ripple layer showing on LCDs the
primary zone places). The box has to show the zone that places the display.
The CPU reconstruction (`compose_authoritative_scene_canvas`) composes the
same two strata, and its full-scene identity copy runs in the stratum of the
one output it stands in for. The single full-scene zone path skips
projection and needs no ordering, because one zone places every output.

The target-space fetch rounds to the nearest texel. That is exact for nearest
outputs and close for others, but Spec 48 §4.2 asks the preview to follow LED
sampling semantics, and equal-size bilinear or area zones can differ on
patterned content. Phase 3 closes that gap; until then the scene preview
fetches nearest texels, and the diagnostic snapshot does not report the
projection filter.

### 5.2 Zone previews

Studio's addressable zone previews (Spec 64 §10, §12.3) are built from
`zone_canvases`, whose converter rejects GPU frames (`frame_io.rs:421`,
`:478`, `:546`). For `Gpu` zones, when `zone_preview_due` admits a frame, the
render thread scales the zone's snapshot on the GPU to the zone-preview
demand's `max_width` and `max_height` (full size when a subscriber asks for
full resolution), reads back that transport-sized payload, and publishes it
as a `ProducerFrame::Surface` entry. Cadence and demand gating are unchanged.
`Cpu` zones keep publishing their canvases as today. Either kind publishes
only while some subscriber selects it through the `zone_preview` topic's
`zones` config: the render thread stages, reads back, and copies previews for
the union of selected zones only, so a zone nobody previews does no preview
work. A bus receiver that registered no selection counts as selecting every
zone.

Two states publish once and then render nothing, so they never give a
publication the cadence skipped a second chance, and both publish outside
it. A hold (a sleep, a pause, or a stop) shows one static off-color frame on
the scene canvas, the `canvas` topic, and every scene zone's preview: the
frame it leaves on the outputs it still drives, or black for a release sleep
and a stop. A frame already rendering when a hold begins ends on the hold's
frame too, so its live picture never lands after the hold's. When no zone
renders anything, the loop renders an idle frame and then idles: that frame
publishes its own picture on the scene canvas and the `canvas` topic, and a
dark preview for every scene zone. Both cover every zone rather than the
selected ones. The entries share one static surface, so they cost no pixel
work, and a subscriber that arrives or retargets during the hold or the idle
still finds its zone dark. Frames that keep rendering keep the cadence.

---

## 6. Unsupported plans and the CPU path

- **CPU compositor backend.** Unchanged. Frames are CPU canvases, and the
  Spec 64 §12.1 CPU per-zone path stays the implementation.
- **GPU backend, zone plan admitted.** `Gpu` source, §3.2.
- **GPU backend, plan refused, zone frames CPU-backed.** The zone composes on
  the CPU and samples on the CPU as a `Cpu` source. A native or color-fill
  zone with Gaussian sampling keeps working exactly as it does today. The
  zone still contributes to the scene canvas: when §5 composes a scene, the
  zone's canvas is uploaded into its snapshot, which then serves projection
  and nothing else. The upload happens on frames that compose a scene
  whenever the zone's current composition key differs from the snapshot's
  `content_key` (§2.1), so a snapshot that was never uploaded, was replaced,
  or fell behind while no consumer asked for a scene is refreshed the first
  time one does.
- **GPU backend, plan refused, zone frames GPU-backed** (a Gaussian zone
  running an HTML effect, or a plan past device limits). An `Unsupported`
  source: the zone holds its last published colors when the published frame
  carries them with a matching shape, and otherwise outputs black. Its layers
  report `LayerHealth::Failed { reason: "gpu_sampling_unsupported:<mode>" }`,
  and diagnose warns under `multi_zone_sampling`, naming the zone. This
  follows Spec 48 §4.3 and is never silent.
- **The keyless readback latch leaves the scene-zone path.**
  `requires_cpu_sampling_canvas` is no longer requested for GPU scene zones.
  The latch stays for its other callers until Spec 56's stage collapse
  retires it.

---

## 7. Telemetry

- `gpu_zone_sampling` reports true for frames whose set has any `Gpu` source.
- New frame metrics: `gpu_sampled_zone_count`, `cpu_sampled_zone_count`,
  `unsupported_zone_count`, `gpu_sampling_passes`, and
  `zone_composition_skips` (zones whose composition key matched).
- `producer_full_frame_copy` must not record
  `surface_to_zone_canvas_materialization` for GPU-backed zones; a test
  asserts it.
- The diagnose `render` category gains `multi_zone_sampling`: pass when no
  zone is `Unsupported`, warn naming each `Unsupported` zone.

---

## 8. Phases and acceptance

### Phase 1: GPU-resident multi-zone (unblocks the rig)

§2, §3, §4, §5.1 admission, §5.2, §6, and §7.

GPU tests run with `HYPERCOLOR_REQUIRE_GPU_TESTS=1`, so a missing adapter
fails rather than skips (`sparkleflinger/gpu/tests.rs:74`). Required cases:

1. Two and three zones with distinct solid fills and overlapping output
   rectangles: each zone's LEDs show that zone's color.
2. Zones with different canvas sizes, plus a display zone composing at a
   third size in the same frame, across several frames, including pending
   and deferred sampling.
3. Parity: for Nearest, Bilinear, and AreaAverage plans, per-zone GPU colors
   match the CPU per-zone path within the existing sampler parity tolerance.
4. A zone whose producer returns a retained frame keeps its generation and
   hits the sampling cache; a zone whose layer changes advances it.
5. Transitions single to multi, multi to single, and multi to multi with
   overlapping zones: overlapped LEDs blend from their own old color to
   their own new color, never through another zone's color.
6. Render failure resumes from retained colors; `Off`, `Hold`, and
   `Fallback(zone)` produce the same LED output as the CPU path.
7. A Gaussian native zone beside a Bilinear HTML zone: the native zone
   samples on the CPU and stays correct; a Gaussian HTML zone reports
   `Unsupported` with health and diagnose surfaces.
8. Media, screen-region, and web-viewport layers in a non-primary zone.
9. Zone previews publish for `Gpu` zones at the demanded size and cadence;
   scene preview and a blended display backdrop are non-black and include
   transitions. With a display zone switching the compositor's size every
   frame, a staged scene preview still completes on a later frame and
   preview and capture hold their cadence across many frames (size switches
   unmap pending preview buffers today, `gpu/compositor/bypass.rs:61`,
   `gpu/preview.rs:120`).
10. The CPU backend produces the same per-zone output as before.
11. No whole-image readback: the scene-zone path never calls
    `latch_sampling_surface_readback`, §7's materialization assertion holds,
    and test-level allocation counters for snapshots, bind groups, and SAT
    buffers stay flat after warmup.
12. The reproduction tests in `render_zones/tests/gpu_layer_latch.rs`
    (`two_bilinear_led_zones_with_gpu_layers_and_lcd_face_keep_their_colors`,
    `two_bilinear_led_zones_with_gpu_layers_keep_their_own_colors`, and
    `single_bilinear_led_zone_off_scene_extent_with_lcd_face_keeps_its_color`)
    are un-ignored and pass.
13. A Gaussian native zone beside a Bilinear HTML zone appears in the scene
    preview, a canvas capture, and a blended display backdrop, including
    when the first scene consumer arrives after the native zone has settled
    and again after it changes while no consumer is present.
14. A zone whose layers are all `Pending` holds its snapshot; a cold-start
    zone holds published colors or goes black by the §2.2 rule; a zone
    resized while its producer frame is retained recomposes into the
    replacement snapshot.
15. A layer adjustment driven by a binding changes the zone's output while
    the producer frame is retained, and a screen-region layer recomposes
    every frame.
16. A live canvas resize (`daemon.canvas_width` and `canvas_height` changed
    while a multi-zone scene runs) keeps every zone sampling correctly.
17. A CPU-backed zone whose assigned outputs override to Bilinear under a
    Gaussian layout default, with `Fallback(zone)` active, samples both its
    assigned and fallback outputs on the CPU.

Live acceptance on the evidence rig: the Default zone running Bubble Garden
plus a ROLI zone running Bubble Garden with Touch Ripple in `screen` holds
the 60 fps tier with all five display faces active for ten minutes;
`frame_liveness`, `led_freshness`, and `multi_zone_sampling` pass;
`gpu_zone_sampling` is true; the Lightpad and LUMI show ripples over
bubbles; every other device shows Bubble Garden; and frame `total_us` p95
stays within 25 percent of the same rig running the single-zone scene.

### Phase 2: preview fidelity

Linear-light bilinear and area filtering in the target-space projection path,
so the scene canvas and zone previews match the CPU raster within tolerance
for every admitted mode on patterned content, including zones whose layout
comes from `zone_layout_preview` (`scene_snapshot.rs:267`).

### Phase 3: GPU Gaussian sampling

A GPU Gaussian-area sampler with matching preview reconstruction, which
retires the `Unsupported` source for Gaussian plans.

---

## 9. Open questions

1. **One pass per zone or one pass for all zones.** One pass with a texture
   binding array would avoid K pass setups but needs
   `TEXTURE_BINDING_ARRAY`, which is not universal. K passes in one encoder is
   the portable baseline; measure before reaching for arrays.
2. **Snapshot copy cost.** Stabilizing copies each zone's compositor output
   into its snapshot, about 1.6 MB per 640x630 zone per changed frame on the
   GPU. Composing straight into the zone's snapshot would remove the copy.
   Worth doing if Phase 1 profiling shows it; Spec 56's stage work may own it.
3. **Compositor size switches.** Size-keyed surface sets already exist
   (§1.3), and Phase 1 decouples sampling from them (§3.4). Switching also
   discards pending preview maps and clears composition state
   (`gpu/compositor/bypass.rs:61`, `:71`; `gpu/preview.rs:120`), so
   preserving pending previews is Phase 1 work, gated by criterion 9.

---

## 10. Review history

**rev 1 to rev 2** (two-lens cross-model review of rev 1, both NEEDS_CHANGES):

- Transitions now blend in LED space in both directions whenever either end is
  multi-zone (§4.1); rev 1 covered only multi-zone targets.
- Retained results store sampled colors, never snapshot textures, and the
  proposed lease assertion is dropped (§2.2, §4.2); rev 1 contradicted itself.
- A per-zone composition key keeps generations stable for retained producer
  frames (§2.1); rev 1's digest would have missed the cache every frame.
- The plan key is an ordered key over every constituent engine (§3.3).
- The blackout mechanism is stated as timing-dependent (§1.1).
- Retention and unassigned outputs moved into Phase 1 (§8).
- Zone previews are preserved from the GPU (§5.2); rev 1 dropped them.
- Each zone carries an explicit sample source, so mixed admissible and
  unsupported zones have defined outcomes (§3.1, §6).
- CPU-backed zones with GPU-unsupported plans stay on the CPU (§6); rev 1
  would have broken Gaussian native zones.
- Preview parity is required for all admitted modes in a later phase (§8).
- Acceptance names executable gates, GPU-required test runs, and the cases
  rev 1 missed (§8).

**rev 2 to rev 3** (round 2: eleven rev 1 findings closed, two partly closed,
five new):

- The composition key includes evaluated layer adjustments and every other
  composition input, and a layer without an identity makes the zone
  uncacheable (§2.1).
- Zones with no enabled layers, all-pending layers, or a cold start have
  defined outcomes (§2.2).
- CPU-composed zones upload into their snapshot for scene projection, so they
  stay in previews, captures, and display backdrops (§2, §6).
- Synthesized fallback outputs are admitted on their own (§4.3).
- Resuming retained colors publishes them unless the published frame already
  matches (§4.2).
- Acceptance adds preview cadence across size switches, names the
  reproduction tests, and covers live canvas resize, mixed-source previews,
  pending zones, and bound adjustments (§8).

**rev 3 to rev 4** (round 3: seven round-2 findings closed, two partly
closed, three new):

- Each snapshot records the key of the content it holds, and every skip and
  upload compares against that, so CPU-zone uploads cannot go stale while no
  consumer asks for a scene, and resized or replaced snapshots are always
  refilled (§2.1, §6).
- Zones with no enabled layers keep today's inactive-zone behavior; rev 3
  promised a dark output the current code never produced (§2.2).
- A CPU-backed zone with any refused range samples on the CPU, which covers
  Gaussian fallback ranges beside Bilinear assigned outputs (§4.3).

**rev 4** (round 4): both lenses closed every remaining finding and returned
PASS with no new blocking issues. Design review only; GPU execution and the
live acceptance run happen during Phase 1.

---

## 11. Implementation status

Phase 1 core landed on branch `nova/multizone-gpu` and was verified live on
the evidence rig on 2026-10-18: the Default zone running Bubble Garden beside
a ROLI zone running Bubble Garden with Touch Ripple in `screen` held the
60 fps tier with all five display faces active, `gpu_zone_sampling` true,
and the blocks receiving frames at their 25 fps device cap. Touching the
Lightpad and the LUMI keys raised ripples over the bubbles on both blocks.

### 11.1 Departures from rev 4

- **Gaussian-area samples on the GPU now (was Phase 3).** The sample shader
  runs it with the CPU sampler's fixed-point arithmetic and matches it
  exactly. Every sampling mode therefore runs on the GPU, so there is no
  `Unsupported` source, no `gpu_sampling_unsupported` health reason, and no
  CPU-backed zone special case: on the GPU backend every zone composes on the
  GPU and samples from its snapshot, whatever its layers' frames started as.
  The §6 rules for refused plans and CPU-backed uploads are superseded. A
  plan past device limits still fails admission for the whole dispatch, and
  the frame then holds its published colors. A frame whose LED shape differs
  from the published one cannot be held whole, so each output takes the §2.2
  rule by itself: it holds its published colors when the published frame
  carries them with a matching shape, and is black otherwise. The same holds
  while the first sample of a new shape is in flight.
- **Retained zone sets hold the published frame (§4.2).** A zone set's colors
  resolve on the GPU after the scene renders, so retention stores no colors
  and resumes as `ReusePublished`. The conditional conversion rev 4 asked for
  is unnecessary because there are no retained colors to compare.
- **Transitions (§4.1).** The single-zone path does not report a one-zone set
  itself. While a transition runs, the composer keeps the single-zone scene
  frame, and the resolver samples it as a one-zone set only when the last
  stable frame was multi-zone. Ordinary frames carry nothing extra.
- **Unassigned fallback (§4.3).** The unassigned outputs are planned in the
  output stage, after LED sampling, so the fallback plan rides the next
  frame's dispatch rather than the current one. The output stage registers
  the plan, laid out over the fallback zone's texture extent, whenever that
  zone's frame is a GPU texture; the resolver adds it as one more pass
  against the texture and keeps the result's tail for the output stage. A
  single-zone scene keeps sampling the compositor output, and the output
  request carries the fallback texture pass beside it in the same
  dispatch, so fallback outputs stay live through transitions. This also
  covers single-zone scenes whose layers compose on the GPU, which sent
  unassigned outputs black before this spec. A completed deferred sample is
  reused only when it was taken with the current request's plans.
  Fallback colors are held only for the zone that sampled them and only
  while their shape matches, so a newly chosen fallback zone shows black for
  a frame rather than the previous zone's pixels.

- **CPU fallback on a GPU-admitted scene (§6).** Reconcile admits CPU zone
  targets and the CPU scene surface only for a scene it cannot keep on the
  GPU, which keeps them out of memory for GPU-resident scenes at any canvas
  size. A frame of a GPU-admitted scene can still need the CPU path. When
  its zone textures went away after admission, the frame renders on the
  CPU. When its projection fails before any zone has a frame, the CPU
  reconstruction stands in for the empty projection. Either path admits
  what it needs on its first such frame and warns once. The next reconcile
  that admits the scene GPU-resident drops them again. Before this, those
  frames failed the whole scene for want of a CPU target or scene surface.

- **Telemetry (§7).** With no `Unsupported` source, `held_zone_count`
  takes the place of `unsupported_zone_count`, and `multi_zone_sampling`
  warns when a frame held zones (a zone with nothing to sample yet) rather
  than when one was unsupported. The counters describe the frame's zone set;
  `gpu_zone_sampling` and the `gpu_sample_*` flags still report whether its
  readback landed.

### 11.2 Defects found while closing Phase 1

The acceptance tests and cross-model review of the branch turned up
defects outside the rev 4 design, each fixed with a test that fails
without it:

- Every compositor size switch and every zone, face, or projection compose
  cancelled the scene preview's pending readback, so a preview that did not
  finish within its own frame never landed (criterion 9).
- A GPU-mode renderer without an explicit device opened separate devices for
  the scene and display compositors, so blended faces went over black.
- A transition into a retained multi-zone scene blended every LED toward
  black, because a retained zone set keeps no colors.
- The immutable scene snapshot pool held two generations, but a fade holds a
  third (its frozen base), so every projected compose of a multi-zone fade
  failed and the incoming scene froze until the fade ended. The pool now
  admits three.
- The sample cache never hit across frames, because composing any output
  cleared it, and compositor size switches rebuilt zone texture bind groups.
- A loading zone's same-frame retry asked for a CPU sampling canvas, which
  entered the shared readback latch (Spec 48 §4.1) and could hand the zone
  another zone's pixels. The retry now stays GPU-resident.
- An interrupted fade through an overlapping multi-zone scene went back to
  sampling the compositor output, because only settled scenes recorded
  per-zone provenance, so an LED could take another zone's color. The fade
  now carries the provenance of the LEDs it last published.
- A zone holding a screen-region crop or an image or GIF layer got no frame
  on the GPU. The GPU compositor takes CPU canvases only at the zone's
  extent, and the CPU fallback cannot read GPU textures, so the zone went
  black and a display face mixing such a layer with an HTML layer
  published nothing. Off-extent canvases now upload into the layer's media
  texture ring whenever the plan needs the GPU, and an unchanged canvas
  uploads once.
- Readback leases carried the sampler's buffer generation, which also
  advances when a Gaussian kernel grows while the readback ring is kept, so
  a sample in flight across the growth never freed its slot. Three growths
  exhausted the ring and froze changing GPU content on the LEDs. Leases now
  carry a generation that advances only when the ring is replaced.
- A fade from overlapping zones into a GPU-composed single zone held the
  published LEDs while its first incoming sample was in flight, and
  recorded the incoming scene's single-zone provenance for them. The next
  frame sampled the overlap-baked crossfade. Held LEDs now keep their own
  provenance, and a fade that starts per zone stays in LED space until it
  ends.
- A zone with layers but no outputs, which Studio creates before any device
  joins it, blacked out every LED and the scene canvas. Its empty projection
  failed projection admission, so the whole scene fell to the CPU scene
  reconstruction, which reconcile had not admitted for a GPU-resident scene.
  Every frame then failed, released every zone resource, re-reconciled, and
  logged the same warning. Projection admission now takes any zone (§5.1),
  and the CPU paths of a GPU-admitted scene admit their resources on demand
  (§11.1). The frame composer logs a scene render failure when it starts or
  changes, and once more when the scene renders again, rather than on every
  frame it persists.
- A fade into a scene-sized HTML effect sampled the crossfade too, because
  the GPU sampler cannot read an imported Servo texture. The composer now
  copies the imported frame into an immutable compositor snapshot for the
  fade to sample. Its test covers the snapshot; the composer wiring has no
  end-to-end test for the same reason as criterion 8 below.

### 11.3 Remaining Phase 1 work

- Criterion 8 for web-viewport layers. Every other criterion has a
  dedicated test, but reconciling a web-viewport layer starts a real Servo
  session, which the render-zone harness cannot host. Those layers render
  through the same effect-layer path the injected-frame tests cover.
- Demand gating for the scene projection (§3.4, §5.1): done. A scene kept
  on the GPU composes its projection only on a frame that makes a preview
  surface from it (a `canvas` subscriber or canvas capture whose frame is
  due, a `scene_canvas` receiver, a screen passthrough) or that a scene
  transition crossfades. Any other frame composes none and carries the last
  picture composed of the same scene, so a transition starts from it. A
  frame that skips its scene pass under load and has a consumer composes
  the picture from the class textures the retained pass kept, rather than
  rendering the scene again. Those textures hold the retained pass's pixels
  until a pass renders over them in place, which a pass that fails partway
  does, so after a failed pass a skipped frame composes no picture until a
  pass is retained again. Nor does it compose the scene canvas when the
  scene cannot be projected on the GPU (a zone without a cached
  projection) or the compositor refuses the projection. In either case its
  consumers take the next picture composed.
  LEDs and screens never read it, a fade out of a per-zone scene included
  (§4.1). On the owner's rig of two zones and about 82
  outputs this was 1.1 to 1.5 ms a frame of passes no surface showed. The
  CPU reconstruction still composes every frame.
- Live acceptance on the evidence rig against the branch build: the
  ten-minute hold with all display faces, frame `total_us` p95 against the
  single-zone scene, and the diagnose checks.
