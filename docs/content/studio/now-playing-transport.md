+++
title = "Now playing & transport"
description = "Select a zone, preview its effect, and control playback from the sidebar or Studio."
weight = 100
+++

The now-playing controls show what each zone is rendering and let you steer it. They live in three places: the **Now Playing panel** at the bottom of the sidebar, the **now-playing chip** in the Studio Stage header, and the **zone tabs** on the Dashboard and Effects preview. The sidebar selector and preview tabs share one selected zone.

{{< img path="img/ui/studio.webp" alt="Studio with the Now Playing panel in the sidebar and the now-playing chip on the Stage" />}}

## The sidebar Now Playing panel

The Now Playing panel sits below the nav and above the collapse toggle. It appears whenever something is rendering, and it carries the pause button and the brightness of the whole rig. In a multi-zone rig it also carries the selected zone's power and brightness. On pages without a preview of their own it adds a live thumbnail, the effect's name, and the transport buttons.

The panel's glow picks up the running effect's colors. When the sidebar is collapsed to its icon rail, the panel keeps the pause button only. Windows narrower than 1120 pixels start with the rail.

### Transport controls

Previous, Next, and Random sit with the live picture: in the corner of the preview on the Dashboard and the Effects page, and beside the player's thumbnail on Media, Devices, and Settings. Studio has none, since it is where you compose rather than flip through effects.

- **Previous** and **Next** step through the effect catalog. They walk the runnable effects in order and wrap around, so Next from the last effect returns to the first.
- **Random** jumps to a random runnable effect, skipping the one already playing when more than one exists.

The rig's own controls stay in the sidebar on every page:

- **Pause / Resume** is global: it pauses or resumes all device output at once, in every scene shape.
- The **brightness slider** beside it sets global brightness from 0 to 100 percent. It pushes updates as you drag, throttled so a fast drag does not flood the daemon.

Previous, Next, and Random act on the zone shown in the preview. Changing the selected zone updates both the preview and these controls on every page.

{% <callout type="info"> %}
Previous, Next, and Random only consider effects flagged `runnable`. The full catalog is browsable from the [Effects](@/effects/_index.md) section; the transport is the quick way to cycle through it without leaving your current page.
{% </callout> %}

### The audio toggle

A small audio button sits beside the rig's brightness. Its behavior depends on the running effect:

- **Audio on:** a waveform icon that lights up on the beat. Click to disable audio.
- **Audio off, effect is audio-reactive:** a muted icon, dimmed. Click to enable audio.
- **Audio off, effect is not reactive:** hidden entirely, since there is nothing to react to.

For the full audio pipeline and device setup, see [Audio setup](@/guide/audio-setup.md).

## Selecting a zone in a multi-zone rig

When your rig has more than one LED zone, the sidebar shows one selected-zone card. The card stays the same height as you add zones. Click its name to open a dropdown containing every LED zone; the list scrolls within a bounded panel rather than growing the sidebar.

Selecting a zone moves the preview, transport, effect controls, and apply target together. The card shows that zone's color swatch, name, and current effect or layer label. An empty zone reads **No effect**. When the zone shows another scene than the one the scene picker names, that scene follows the effect, such as **Breathing · Evening**. Zones that are off are marked **(off)** in the dropdown.

Use the arrow keys to move through the open list, Home or End to jump, and Enter to select. Escape closes the dropdown.

### One zone's power and brightness

The card has a row of controls under the selector, and they act on the selected zone only. Like the card, the row appears with the second LED zone.

- The **power button** turns the zone on or off. Its glyph is struck through while the zone is off, and its tooltip names the target, such as **Turn Keyboard off** or **Turn Desk on**. Other zones keep rendering.
- The **brightness slider** dims the zone, and the percent beside it shows how far. The lights follow as you drag.

Zone brightness multiplies with global brightness, so a zone at 50% while the whole rig is at 50% looks like a rig at 25%. To keep the two sliders apart, the global one is labeled **All zones** whenever the zone row is there.

The pause button beside the rig's brightness stops and restarts all device output. Its tooltip reads **Pause all output** or **Resume all output**. Global brightness also applies to every zone.

Under the hood, the power button flips that zone's `enabled` flag through a guarded zone PATCH, not the global stop. While Studio is open, power and brightness changes made here join Studio's history, so `Ctrl+Z` takes them back like changes from the tab menu, with a whole drag or held arrow key as one step; on other pages they are written with no undo step. A brightness drag carries no revision guard, so the newest value wins. If the daemon refuses it, a toast says so once and the slider returns to the zone's real brightness when you let go. For the power button, if the scene changed underneath you between read and write, the toast reads **"Scene changed, try again"** and the panel reloads rather than clobbering someone else's edit. That optimistic-concurrency contract is shared across Studio; see [Zone API and concurrency](@/studio/zone-api-and-concurrency.md) for how the revision guard works.

## The Studio Stage now-playing chip

The Stage header carries its own now-playing chip, and it does a different job from the sidebar's. It counts the open zone's layers and names the **top layer** of the zone or screen: the layer's own name, else the name of the effect it runs, else its source kind. It reads **No layers** when the stack is empty, and a screen showing its display's stored default face adds a **Default** badge. When those layers belong to another scene than the one the scene picker names, the scene's name follows. Clicking the chip toggles the composition panel, the way layer editing opens in Studio, so the chip is your handle on the layer stack.

The chip appears for every LED zone and every screen, because both carry a layer stack and both need a way to open that panel. For how the layer stack itself works, see [Layers](@/studio/layers.md).

{{< img path="img/ui/ui-studio-zones.webp" alt="The Studio Stage header with the now-playing chip naming the open zone's top layer" />}}

## The preview's zone tabs

In a multi-zone rig, the preview on the Dashboard and the Effects page shows a row of compact zone tabs in its info overlay, one per LED zone: the zone's identity dot, its name, and one status glyph, the same ones the Studio tabs use (a warning for a failed layer or a zone with no devices, a power-off glyph for a zone that is off). Below the tabs, a caption names what the selected zone is showing. With a single zone the tabs are hidden and the preview shows the effect's own title instead.

The tabs choose the app's **target zone**. Selecting one moves the preview, the controls, the presets, and the target for the next effect apply together, and Studio opens on that zone next time. The arrow keys move between the tabs and select as they go. Hovering a tab reads **Show and edit** and the zone's name.

The tabs, preview caption, and sidebar selector share the same zone selection and scene data. Selecting a zone in either place updates the other.

## Where the panel runs, and in what mode

The sidebar canvas thumbnail behaves differently depending on the page you are on. On pages that already have their own large preview, the sidebar drops the redundant thumbnail and instead drives the ambient palette. On `/`, `/effects`, and `/studio`, the Now Playing canvas runs in **Palette** mode: it extracts colors from the live frame to tint the chrome rather than drawing a second copy of the effect. Every other page (`/media`, `/devices`, `/settings`) shows the live thumbnail instead.

Both preview modes follow the selected zone. Navigating to another page keeps that selection.

## How it all connects

{% <mermaid> %}
graph TD
    Scene[Active scene] --> ZE[Per-zone effect state]
    ZE --> Selector[Sidebar zone selector]
    ZE --> Tabs[Preview zone tabs]
    Tabs -->|select| Target[Target zone]
    Selector -->|select| Target
    Target --> Preview[Preview and transport]
    Selector -->|power of selected zone| PATCH[Guarded zone PATCH]
    PATCH -->|enabled flag| Scene
    Selector -->|brightness of selected zone| Live[Live zone PATCH]
    Live -->|brightness| Scene
    Chip[Stage now-playing chip] -->|click| Comp[Composition panel]
{% </mermaid> %}

## Related pages

- [Studio overview](@/studio/overview.md): the Scene, Zone, Layers, and Layout model.
- [Zones](@/studio/zones.md): add, color, turn off, dim, and reorder the zones that partition your rig.
- [Effects and controls](@/studio/effects-and-controls.md): applying effects to a zone and tuning them live.
- [Multi-zone walkthrough](@/studio/multi-zone-walkthrough.md): split a rig into zones step by step.
