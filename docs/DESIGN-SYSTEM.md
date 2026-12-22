# Luminary Design System

Hypercolor's visual language: a cinematic control surface that lives and
breathes light.

**Codename:** Luminary (ambient reactivity), Prism (layered glass)
**Status:** Shipped. This is the canonical visual language for every Hypercolor
surface, not a proposal.
**Scope:** The web UI (`crates/hypercolor-ui/`) and any future surface that
renders application chrome.
**Last reconciled with code:** 2026-12-21

> **Source of truth.** Exact token values live in
> `crates/hypercolor-ui/tokens/primitives.css` and `tokens/semantic.css`;
> component styles live in `crates/hypercolor-ui/input.css`. This guide explains
> the *system*: the intent, the rules, how the pieces fit. When the guide and
> the CSS disagree, the CSS wins and this guide is the thing to fix. Treat that
> drift as a bug, not a fork.

Where [`docs/design/01-ux-philosophy.md`](design/01-ux-philosophy.md) defines how
Hypercolor *behaves* (interaction model, personas, workflows), Luminary defines
how it *looks*. The two are complementary; neither overrides the other.

---

## 1. Philosophy

The UI is a **dark scrim around light**. Inspired by Robert Irwin's theatrical
scrims and VJ lighting consoles, the interface defers to the RGB effects it
controls. Restrained chrome provides the stage; the effects, previewed live on
canvas, provide the drama.

These principles govern every decision in this system.

**1. The light is the star.** UI chrome is neutral and recessive. Saturated
color enters the interface only through live effect previews, category
semantics, and ambient reactivity. It does not enter through decorative
UI elements. If a surface competes with the canvas for attention, the surface is
wrong.

**2. Depth through luminance, not shadow.** Higher elevation means a brighter
surface, not a darker drop shadow. On a near-black canvas there is nowhere
darker to go. Layers separate through luminance steps and hairline borders.
Box-shadow is reserved for the page-header elevation exception (§6.3) and
colored *glows*, which communicate energy rather than depth.

**3. The UI breathes.** The active effect's dominant hue feeds local
`--ambient-hue` bindings on scrollbars and preview halos. The
interface subtly mirrors the light it orchestrates. It is alive without being
busy.

**4. Drama is rationed.** Restraint is the default; cinematic moments are
deliberate and rare. One orchestrated entrance per navigation. One ignition
flourish per effect swap. One wildly expressive logo, quarantined to the
sidebar. Spend drama where it lands; never spray it across every hover.

---

## 2. System Anatomy

Luminary is a CSS-first token system processed by Tailwind v4: token files, a
component stylesheet, and a build hook.

```
crates/hypercolor-ui/
  tokens/
    primitives.css   Tier 1: raw OKLCH values + @theme registration
    semantic.css     Tier 2: intent-mapped tokens, swapped per theme
  input.css          Tier 3 component styles, utilities, animations, logo
  tailwind.config.js Reference documentation only; Tailwind v4 ignores it
```

The Trunk pre-build hook runs the Tailwind v4 CLI over `input.css` (which
`@import`s both token files) and emits `tailwind-out.css`. Every custom property
declared under `@theme` in `primitives.css` auto-generates Tailwind utility
classes: declare `--color-surface-base` and `bg-surface-base` exists.

`tailwind.config.js` is **quick-reference documentation, not configuration.**
Tailwind v4 ignores it unless a CSS file opts in with `@config`, and none does.
Never wire a token there expecting it to work; put it in `tokens/`.

### The Tiers

```
Tier 1  Primitive   Raw OKLCH values. Never referenced by components.
Tier 2  Semantic    Intent-mapped tokens. Swapped per theme. Components use these.
Tier 3  Component   Tailwind aliases and component classes built on Tier 2.
```

Theme switching happens at **Tier 2 only**. Tier 1 is constant; Tier 3 is
theme-agnostic. This is the discipline that keeps light mode free.

---

## 3. Token Architecture

### 3.1 Tier 1: Primitives

Raw values in OKLCH, declared under `@theme` in `primitives.css`. OKLCH is
non-negotiable: its perceptual uniformity makes contrast predictable and lets
light mode be derived rather than hand-tuned.

**Neutrals.** The neutral scales carry a violet undertone (hue 280) so the
chrome never reads as dead gray. `void` is the dark-mode surface ramp; `cloud`
is the light-mode ramp.

| Step | `void` (dark) | `cloud` (light) |
| ---- | ------------- | --------------- |
| 1 | `oklch(0.110 0.020 280)` (deepest) | `oklch(0.985 0.005 280)` (brightest) |
| 2 | `oklch(0.130 0.018 280)` | `oklch(0.960 0.008 280)` |
| 3 | `oklch(0.155 0.016 280)` | `oklch(0.930 0.010 280)` |
| 4 | `oklch(0.185 0.014 280)` | `oklch(0.890 0.012 280)` |
| 5 | `oklch(0.220 0.012 280)` | `oklch(0.840 0.014 280)` |
| 6 | `oklch(0.280 0.010 280)` | `oklch(0.780 0.016 280)` |

Chroma falls as lightness rises: deep surfaces carry more violet, bright
surfaces nearly none. This keeps the dark UI rich and the light UI clean.

**SilkCircuit accents.** The palette is shared across Bliss's tooling ecosystem.
Interactive chrome and status components consume it through semantic tokens.

| Token | OKLCH | SilkCircuit source hex | Role |
| ----- | ----- | ---------------------- | ---- |
| `--color-purple` | `oklch(0.65 0.30 320)` | `#e135ff` | Primary accent |
| `--color-cyan` | `oklch(0.88 0.18 175)` | `#80ffea` | Interactive focus |
| `--color-coral` | `oklch(0.72 0.22 350)` | `#ff6ac1` | Secondary accent |
| `--color-yellow` | `oklch(0.93 0.15 105)` | `#f1fa8c` | Warnings, attention |
| `--color-green` | `oklch(0.85 0.22 155)` | `#50fa7b` | Success |
| `--color-red` | `oklch(0.68 0.22 25)` | `#ff6363` | Error, danger |
| `--color-blue` | `oklch(0.72 0.12 260)` | `#82aaff` | Info |

The hex column is the palette's SilkCircuit lineage value and the exact numeric
triplet the `--glow-rgb` system uses (§4.2). It is **not** a preview of the
OKLCH beside it. The tokens were re-tuned from those hexes and none of them
round-trip: purple renders `#d91dfc`, cyan `#00fdd1`, coral `#ff5cb8`,
yellow `#f7ed6c`, green `#00f68b`, red `#ff4c4d`, blue `#78a5ef`. Cyan, coral,
green, and red sit outside sRGB and clip on the way out, cyan worst of all.
Read the two columns as two related systems, never as one value written twice.

`--color-purple-hover` and `--color-purple-light` extend the primary accent.
Data visualization and decorative spectra may use a primitive directly when
the hue itself distinguishes one series from another.

**Other primitives.**

- **Type:** `--font-sans` (Satoshi, falling back to Inter then system),
  `--font-mono` (JetBrains Mono, falling back to Fira Code then SF Mono),
  `--font-display` (Satoshi).
- **Motion easings:** `--ease-silk` `cubic-bezier(0.4, 0, 0.2, 1)`,
  `--ease-spring` `cubic-bezier(0.34, 1.56, 0.64, 1)`, `--ease-out`
  `cubic-bezier(0, 0, 0.2, 1)`.
- **Motion durations:** `--duration-fast` 120ms, `--duration-normal` 200ms,
  `--duration-slow` 400ms.
- **Radii:** `--radius-sm` 2px, `--radius-md` 4px, `--radius-lg` 6px,
  `--radius-xl` 8px. The system is **sharp**: 8px is the largest corner in the
  product. Pills use `999px`; circles use `50%`. Nothing else.
- **Spacing:** `--spacing-xs` 4px, `--spacing-sm` 8px, `--spacing-md` 16px,
  `--spacing-lg` 24px, `--spacing-xl` 32px.

### 3.2 Tier 2: Semantic Tokens

Intent-mapped tokens in `semantic.css`. Components reference these, never Tier 1.
Dark mode lives under `:root, [data-theme="dark"]`; light under
`[data-theme="light"]`. A token whose value depends on the theme is defined in
both, which is what makes a theme swap a single attribute flip. The few that do
not (`--glass-blur`, `--glass-saturate`, `--ambient-hue`, and the brand-stage
colors) are set once, in the dark block.

**Surfaces** map the neutral ramps to elevation intent. In dark mode each step is
brighter than the last. In light mode each step is darker, except cards, which
are white.

| Token | Dark | Light | Use |
| ----- | ---- | ----- | --- |
| `--surface-base` | `void-1` | `cloud-1` | Page background |
| `--surface-raised` | `void-2` | `cloud-2` | Sidebar, header |
| `--surface-overlay` | `void-3` | `white` | Cards, panels |
| `--surface-sunken` | `void-4` | `cloud-3` | Inputs, wells |
| `--surface-hover` | `void-5` | `cloud-4` | Hover states |
| `--surface-active` | `void-6` | `cloud-5` | Pressed, selected |

**Text:** `--text-primary` (near-white in dark, near-black in light, never pure
either way), `--text-secondary` (supporting copy), `--text-tertiary` (metadata,
placeholders), `--text-inverse`. All three clear 4.5:1 on every surface token in
both themes. Never fade one with an alpha suffix (`text-fg-tertiary/50`): the
tertiary step is already the quietest readable text, and any alpha drops it
below AA. A decorative separator takes `text-edge-strong`; a disabled control
fades as a whole with `opacity`. The text tokens follow the theme, so text on a
surface that is black in both themes (a live preview, a video, their overlays)
takes `text-white/70` or lighter instead.

**Borders:** `--border-subtle`, `--border-default`, `--border-strong`,
`--border-focus`. Dark-mode borders are white at 10%, 16%, and 22% opacity;
light mode is black at 10%, 16%, and 24%. `--border-focus` is cyan in dark,
purple in light.

**Accent:** `--accent`, `--accent-hover`, `--accent-muted`, `--accent-subtle`.
The muted and subtle washes differ per theme: 12% and 6% in dark, 10% and 5% in light. Light
mode also desaturates and darkens the accent so it does not vibrate against
bright surfaces.

**Status:** `--status-success`, `--status-error`, `--status-warning`,
`--status-info` resolve to the green, red, yellow, and blue primitives in dark
mode. Light mode substitutes independently darkened values rather than
re-tinting the same ones, and shifts warning toward amber
(`oklch(0.58 0.14 85)` against the dark `oklch(0.93 0.15 105)`).

**Glows:** `--glow-accent` with its `-50`, `-70`, and `-80` alpha steps,
`--glow-focus`, and `--glow-focus-soft`. `--selection-bg` colors selected text.

**Glass:** `--glass-bg`, `--glass-bg-dense`, `--glass-border` (§7). Ambient tokens
are covered in §9.

### 3.3 Theme Switching

Theme is a `data-theme` attribute on `<html>` (`dark` is the default and the
unattributed fallback). The preference persists to `localStorage` under
`hc-theme` (`dark`, `light`, or `system`) and is restored by an inline script in
`index.html` **before first paint**, so there is no flash. Settings → Appearance
changes it live: `src/theme.rs` writes the key, sets `data-theme`, and follows
the operating system while the choice is Match system. The choice belongs to
the browser, not the daemon, so each device keeps its own.

Dark is the primary, fully-featured mode. Light is a real, supported complement
for daytime use, not an afterthought, but it is derived from the same system
rather than designed separately. **Every component must work in both.** Test
`[data-theme="light"]` before calling a surface done.

### 3.4 Tier 3: Component Aliases

Tailwind v4 generates a utility class from every `@theme` custom property.
Components use the readable aliases, not raw `var()`.

| Family | Utilities |
| ------ | --------- |
| Surfaces | `bg-surface-{base,raised,overlay,sunken,hover,active}` |
| Text | `text-fg-{primary,secondary,tertiary}` |
| Borders | `border-edge-{subtle,default,strong,focus}` |
| Accent | `{bg,text,border,ring}-accent{,-hover,-muted,-subtle}` |
| Status | `{bg,text,border}-status-{success,error,warning,info}` |
| Palette | `bg-{purple,cyan,coral,yellow,green,red,blue}` |
| Radii | `rounded-{sm,md,lg,xl}` |

Note the deliberate naming: surfaces keep the `surface-` prefix, but text aliases
are `fg-*` and borders are `edge-*`. The short forms avoid the awkward
`text-text-*` and `border-border-*` doubling. Only the families in the table
resolve. There is no bare `text-fg`, no `text-muted`, no `text-dim`, and no
`bg-layer-*`: Tailwind v4 generates a utility only where an `@theme` property
exists, and `primitives.css` declares none of those. Writing one produces a
class that renders nothing.

**Aliases resolve at the document root.** `text-fg-primary` always takes the
page's theme. The preview cabinet and the layout canvas are dark in both themes,
so an overlay on them sets `data-theme="dark"` and reads the semantic variables
directly, as in `text-[var(--text-primary)]`. An alias there turns near-black in
the light theme and disappears.

---

## 4. Color and Accent Discipline

**Electric purple is the only accent in UI chrome.** Buttons, toggles, active
states, slider thumbs, the sidebar active-indicator bar, focus partners: all
purple. A single confident accent is what separates a control surface from a
toy.

Every other SilkCircuit color appears **only** in semantic contexts:

- **Category semantics.** Effect categories carry color (see §4.1).
- **Status.** Success green, error red, warning yellow, info blue.
- **Data and devices.** Visualizations, device backend indicators, per-device
  accents.

If you reach for cyan or coral to decorate a button, stop. That is a category or
status signal leaking into chrome.

### 4.1 Category Color Map

Effect categories map to a badge style and an accent RGB triplet via
`category_style()` in `src/style_utils.rs`, the single source of truth.

| Category | Color | RGB triplet |
| -------- | ----- | ----------- |
| `ambient` | Neon cyan | `128, 255, 234` |
| `audio` | Coral | `255, 106, 193` |
| `generative` | Success green | `80, 250, 123` |
| `particle` | Electric purple | `225, 53, 255` |
| `scenic` | Soft pink (accent hover) | `255, 153, 255` |
| `interactive` | Info blue | `130, 170, 255` |
| `fun` | Light purple | `189, 0, 221` |
| `source` | Electric yellow (status warning) | `241, 250, 140` |
| `utility`, unknown | Tertiary gray | `139, 133, 160` |
| `display` | Coral | `255, 106, 193` |

The triplet feeds the `--glow-rgb` system below. The category set is not open:
it is fixed by the `EffectCategory` variants in
`crates/hypercolor-types/src/effect.rs`, and `category_style()` carries exactly
one arm per variant plus a fallback. Adding a category means adding the variant
first, then the arm, then this row.

### 4.2 The `--glow-rgb` Named-Accent System

CSS cannot extract RGB channels from an `oklch()` value, but colored glows and
gradients need numeric channels for `rgba()`. Luminary solves this with a single
custom property, `--glow-rgb`, holding an `R, G, B` triplet.

Component classes (`.edge-glow-accent`, `.card-hover`, `.btn-press`,
`.chip-interactive`, and others) read `--glow-rgb`, defaulting to electric
purple. You set it with a named-accent class instead of spraying raw triplets
through component source:

```
.accent-purple  brand, page headers       .accent-yellow  warnings, timestamps
.accent-cyan    live state, widgets        .accent-green   success states
.accent-coral   display-face chrome        .accent-red     errors
.accent-pink    media library identity
```

For dynamic colors (a preset row painted from its own control values, a card
glowing in its effect's category color), set `--glow-rgb` inline from the
`category_style()` triplet. Never hardcode a raw `rgba(225, 53, 255, ...)` in a
component when a token or `--glow-rgb` will do.

### 4.3 Device Accents

Each device gets a deterministic two-color accent gradient hashed from its ID.
`device_accent_colors()` runs an FNV-1a hash to pick a primary hue, places a
secondary hue `+40°` away, and converts both from HSL to RGB. Same device, same
colors, every session: identity without a stored palette.

---

## 5. Typography

**Satoshi** is the interface typeface, a geometric sans with more personality
than Inter, tighter metrics, and an excellent weight range. It reads as
*designed*. **JetBrains Mono** carries every number, metric, hex value, and code
fragment. **Sora** is the display face and does one job, the page title (§5.2).
Satoshi loads from Fontshare and the others from Bunny Fonts (both
privacy-respecting, no Google tracking); they are the only faces the app
fetches.

The root is set to `font-size: 112.5%` (an 18px base), so `1rem` is 18px. Body
text runs `letter-spacing: -0.01em` with `line-height: 1.5`; headings tighten to
`-0.02em` and `1.2`. Stylistic sets `cv02 cv03 cv04 cv11` are on globally.

### 5.1 Type Scale

| Level | Size | Weight | Tracking | Use |
| ----- | ---- | ------ | -------- | --- |
| Display | 28px | 700 | -0.03em | Page titles |
| Title | 20px | 600 | -0.02em | Section headers, card names |
| Heading | 16px | 600 | -0.015em | Subsections, panel headers |
| Body | 14px | 400 | -0.01em | Primary content |
| Label | 12px | 500 | 0 | Control labels, nav items |
| Caption | 11px | 500 | 0.01em | Metadata, badges, timestamps (`text-caption`) |
| Micro | 10px | 500 | 0.02em | Axis ticks, uppercase micro labels (`text-micro`) |

Micro is the floor. Nothing in the UI renders smaller, and no component writes
an arbitrary `text-[Npx]` below Label: `text-caption` and `text-micro` are the
two steps, declared in `primitives.css`.

Mono scale: 14px/500 for hex values in pickers, 12px/400 for status values and
the FPS counter, 10px/400 for slider values and RGB channels. Mono runs with
ligatures off (`liga 0`).

The Display row is the ramp's top step, not a description of the page header.
The shipped page title is `.page-title`: 21px, weight 500, +0.02em, in Sora
(§5.2), and it steps down on the tighter phone header row.

### 5.2 Display Faces

These families load in `index.html`: **Satoshi** (the variable
face, weight axis 300 to 900, upright and italic, from Fontshare, which is the
only CDN that carries it; Bunny Fonts does not, and a request there returns no
faces), **JetBrains Mono** (400/500/600 plus 400 italic, from Bunny), and
**Sora** (400/500/600, from Bunny). Nothing else is fetched, so any face named
in a stack without one of those behind it silently falls back. Because
Satoshi is variable, every weight the type scale asks for (including 600)
renders as a true instance rather than a synthesized one.

Text renders with `text-rendering: geometricPrecision`. Chromium on Linux
otherwise snaps glyph advances to whole pixels on a 1x display, which closes up
the word spaces in small Satoshi. Form controls reset the property, so the base
styles hand it back to them.

**Sora** is the display face, and it has exactly one job: `.page-title` in
`input.css`, at 21px, weight 500, +0.02em tracking, with an accent-forward
gradient clipped to the glyphs (a bright tint of the page's accent leading into
the full accent and out to an adjacent-hue tail, plus a dark-only neon halo and
a light-mode re-mix toward ink). `PageHeader` picks the accent through the
`.page-title-*` variants. Do not reach for Sora elsewhere. `--font-display`
still resolves to Satoshi; Sora is applied directly by the `.page-title` rule
rather than through a token.

---

## 6. Surfaces and Elevation

### 6.1 The Layer Model

```
surface-base ─── page background
  surface-raised ─── sidebar, header
    surface-overlay ─── cards, panels
      surface-sunken ─── inputs, wells
```

Dark mode brightens each step; light mode darkens it. Layers separate with a 1px
`--border-subtle` hairline, not a shadow.

### 6.2 Edge Glows

Soft glows stand in for elevation shadows. `.edge-glow` is the neutral panel
treatment: a faint border-tinted ring plus a 1px inner highlight.
`.edge-glow-accent` adds a colored bloom driven by `--glow-rgb` (§4.2).
An empty `.preview-glow` decoration surrounds the live canvas with an
ambient-reactive halo (§9).
`.modal-glow` and `.dropdown-glow` are the floating-element variants. These
glows read as *energy*, not depth.

### 6.3 Where Shadows Are Allowed

A brighter surface and a hairline cannot separate something from content that
moves or changes behind it. Those elements get a real black shadow:

- **The page header**, which content scrolls beneath. `.page-header-elevation`
  carries a layered shadow, lighter in light mode.
- **Elements that float over the page**: dropdowns (`.dropdown-glow`), the color
  picker (`.color-picker-popover`), and toasts.

Cards, panels, and everything else in the page's own flow get none. If you are
about to add one there, use a luminance step or a border.

---

## 7. Glass (Prism)

Prism is the layered-glass treatment for **floating elements only**, such as the
command palette, toasts, and the phone tab bar. Never for primary surfaces.

Only `.glass` is literal glass:

- **`.glass`** is true translucency: `var(--glass-bg)` plus
  `backdrop-filter: blur(12px) saturate(1.15)` and a 1px `--glass-border`.
- **`.glass-dense`** is a *solid* `--surface-overlay`, no blur.
- **`.glass-subtle`** is a *solid* `--surface-raised`, no blur.

The "dense" and "subtle" variants are solid on purpose. Real `backdrop-filter` is
expensive and, stacked, turns text mushy; most panels that once wanted glass read
better, and faster, as a solid raised surface. Reach for `.glass` only when the
translucency genuinely communicates layering. Under `prefers-reduced-motion`,
`.glass` drops its `backdrop-filter` entirely.

---

## 8. Motion

Motion is purposeful, never decorative. Every animation communicates an
entrance, a state change, or feedback. Spring easing
(`--ease-spring`) is for interactive elements that should feel physical: buttons,
toggles, thumbs. Silk easing (`--ease-silk`) is for transitions and reveals.

### 8.1 Entrance Animations

Each entrance keyframe has an `.animate-enter-*` utility class. Pair them with `.stagger-1` through `.stagger-12` (30ms steps) for the one
orchestrated cascade per navigation.

| Class | Keyframe | Duration | Easing |
| ----- | -------- | -------- | ------ |
| `.animate-enter-up` | `enter-up` | 350ms | silk |
| `.animate-enter-fade` | `enter-fade` | 250ms | silk |
| `.animate-enter-right` | `enter-right` | 350ms | silk |
| `.animate-enter-left` | `enter-left` | 350ms | silk |
| `.animate-enter-scale` | `enter-scale` | 250ms | spring |
| `.animate-enter-pop` | `enter-pop` | 350ms | spring |
| `.animate-enter-down` | `enter-down` | 300ms | silk |
| `.animate-enter-sheet` | `enter-sheet` | 280ms | silk |

The `enter-*` prefix is the convention; new entrance animations join it.
`.animate-swap-in` (220ms) covers content that replaces other content in place.

**Entrances use `backwards` fill, not `both`.** The first frame holds through the
stagger delay, and then the element returns to its own styles. A finished `both`
animation keeps its transform, which holds a compositor layer and makes the
element the containing block for anything fixed inside it. The bottom sheet has no
fill at all, because the drag moves it with an inline transform.

**Keyframes fade, scale, and lift. They never position.** Centering an element
inside its entrance shifts it away from where its own style puts it.

### 8.2 Micro-Interactions

Reusable interaction classes, all tuned to feel like physical light:

- `.card-hover`: **no lift.** The border brightens, a glow emanates, and
  `brightness(1.06)` warms the surface; pressing squishes to `scale(0.97)`.
- `.btn-press`: brightens on hover, presses down to `scale(0.92)`.
- `.chip-interactive`: scales up with a glow halo.
- `.nav-item-hover`: inner glow, no translation.
- `.player-btn`: scale plus glow.
- `.toolbar-action`: a surface wash and brighter text, with no glow and no
  growth, so a row of them stays quiet.

Every `:hover` rule sits inside `@media (hover: hover)`. Without it, a tap leaves
the control stuck in its hover look.

### 8.3 Continuous and Ambient

`breathe`, `borderGlow`, `edgeShimmer`, `dotPulse`, `shimmer`, `glowPulse`,
`eqBar`, and others drive living detail: pulsing status dots, breathing active
states, equalizer bars. Use them sparingly; they are seasoning.

### 8.4 Effect-Swap Cinematics

When the active effect changes, the preview cabinet runs a deliberate ignition
sequence. `canvasIgnite` blooms the canvas in from a dim curtain tinted with the
new accent, `cabinetIgnite` pulses an accent glow behind the cabinet border, and
`effectSwap` (with staggered `-2` and `-3` variants) settles the new title,
description, and category chip into focus. This is rationed drama (§1, principle
4): the payoff moment for the product's core action.

### 8.5 Reduced Motion

`@media (prefers-reduced-motion: reduce)` suppresses entrance, continuous,
ignition, and logo animations, and disables `backdrop-filter` and the noise
overlay. **Any new continuous or entrance animation must be added to that
block.** Motion is an enhancement, never a requirement.

---

## 9. Ambient Reactivity

The signature behavior. The UI subtly takes on the color of the light it is
controlling.

**How it works.** A component samples the live canvas frame for a dominant hue.
The math is a circular mean over pixel data, using sin and cos so the wrap at
360° is handled correctly. App-owned hue state survives route remounts. Each
visual consumer binds `--ambient-hue` locally, resolving its OKLCH colors from
static theme channels. The document root never receives a hue update.

| Channel | Intensity | Tints |
| ----- | --------- | ----- |
| `--ambient-glow-alpha` | 6 to 8% | Preview halo |
| `--ambient-border-alpha` | 12 to 15% | Preview edge glow |
| `--scrollbar-alpha` | 12 to 18% | Scrollbar thumb |

`.preview-glow` drifts to each new hue over 2s on the `--ease-silk` curve, so
hue shifts drift rather than snap. The drift runs on `--ambient-hue-drift`, a
registered `<number>` that does not inherit, so each frame of it restyles the
childless halo decoration. The shadow still paints; moving it to a decoration
does not turn OKLCH shadow interpolation into a compositor animation.

**Discipline.** Hue extraction runs on a low-priority cadence, not the render
loop and not every frame. The hue publishes at most once a second and only
when it moves at least 4°
(`AmbientHuePublisher` in `src/ambient.rs`); the published value is unwrapped
so CSS always turns the short way around the wheel. Interpolation happens in
CSS. Both hue properties are registered with `inherits: false`. The halo
resolves the `--ambient-l`, `--ambient-c` and `--ambient-*-alpha` channels
against its own drift. Visible scrollbar owners use `.ambient-scroll` and a
local hue binding; unrelated elements keep `scrollbar-color: auto`. Custom
dropdown scrollbars and hidden scrollbars retain their own styling. Before the
first publish, the hue is `320` (purple). Ambient reactivity is a
progressive enhancement: the UI is correct and complete without it.

---

## 10. Noise and Texture

A fractal-noise SVG overlay (`.noise-overlay::before`, fixed, `z-index: 9999`)
gives flat surfaces tactile materiality. Intensity is a token, `--noise-opacity`,
set to **1.4% in dark mode and 0.6% in light**, kept deliberately low so it
grains the surface without ever reading as dirt. The overlay is removed entirely
under `prefers-reduced-motion`.

---

## 11. The Hypercolor Logo

One canonical trinity mark, quarantined to the sidebar. The glyph itself never
moves. The light behind it does, and that single slow drift is the whole of the
brand's motion budget.

The expanded rail renders the vertical lockup
(`/assets/brand/lockup-vertical-color.png` at `h-24`) over a `.logo-bg-mark`
aura: a radial gradient of the accent purple at 18% opacity fading to
transparent at 65%, blurred 6px, running `markChillAura` for a full 360 degree
hue rotation over 24 seconds, linear and infinite. The collapsed rail swaps to
the square mark (`/assets/brand/mark-color.png` at `w-8 h-8`) with no aura
behind it. Both images carry
`.logo-mark-image`, a 14px accent drop shadow at 32% opacity.

`.logo-container` presses to `scale(0.97)` on `:active` and still sets
`cursor: pointer`, which is a leftover affordance: nothing binds a click
handler to the mark today. `.logo-bg-mark` sits in the reduced-motion block, so
the aura holds a still frame when the user asks for less motion.

The mark's restraint is *principle 1 applied to the brand itself*. The one
place the system could justify spending drama, it spends a hue drift instead.
Do not reintroduce per-mode variants, and do not let brand motion migrate into
components.

---

## 12. Component Patterns

### 12.1 Cards

Panel and settings cards sit on `--surface-overlay` with a 1px
`--border-subtle` edge and `rounded-xl`. The effect card keeps that border and
radius but supplies its own background: a radial gradient built from the
category triplet, with a cached thumbnail and then a curated cover image
painted over it when either is available. Its accent comes from the thumbnail's
own palette, so the glow matches the picture, and falls back to the category
color until there is one.

Hover is `.card-hover`: the border brightens to `--accent-muted`, a
`--glow-rgb` bloom emanates, and the whole card goes to `brightness(1.06)`.
There is no lift and no translation. Press squishes to `scale(0.97)`.

The active effect card does not animate. It holds a brighter `--accent` border
at 50%, an inset accent ring, and a short `--accent` bar centered on the top
edge. Favorite tiles hold the same border. `breathe` fades what it runs on, so it
belongs to decoration such as an empty panel's halo, never to a card with text.

### 12.2 Sidebar

Surface `--surface-raised`. Brand mark on top, a Search button that opens the
command palette, nav items (icon plus label), a spacer, the "Now Playing" block,
and a collapse toggle. Now Playing takes its tint from a palette sampled off the
running effect, bound as `--np-primary` and `--np-secondary` on the block itself.
Active nav item: a 3px left bar in `--accent` carrying its own accent glow, and
the label lifts to `--text-primary`. There is no background wash on the active
item. Inactive items sit at `--text-tertiary` and take a `--surface-hover` wash
plus a 24px inner glow on hover, with no translation.

The sidebar is a 224px column or a 56px icon rail. A window narrower than 1120px
starts on the rail and a wider one on the full column; a choice made in either
band is remembered for that band only. The rail has no room for extension footer
widgets, so it links to the `mobile_only` pages those widgets lead to.

The player carries a level for the whole rig and, with several zones, one for the
selected zone. Each says what it moves: the zone's name beside its own, and "All
zones" beside the rig's. Previous, next, and random sit with the live picture,
where their result shows: on the page's own preview, or beside the player's
thumbnail on a page without one. The rail keeps the pause button, plus those three
on a page without a preview.

In light mode the logo sits on `--gradient-brand-stage`, because the wordmark is
drawn for dark.

### 12.3 Controls

- **Slider.** The base `input[type="range"]` is a 5px `--border-subtle` track
  with a 14px `--accent` thumb and a `--glow-accent` bloom that brightens and
  scales 1.15x on hover. `.slider-silk` is the refined variant: a 4px track
  filled up to a 14px white thumb whose glow reads
  `--glow-rgb`, scaling 1.2x on hover and 0.95x on press. `.color-channel`
  overrides the base with a 10px transparent track and a white thumb.
- **Value slider.** `ValueSlider` (`src/components/value_slider.rs`) is the one
  labelled slider for a number an effect or a layer owns: a `.slider-silk` track,
  a mono readout in the accent, and a reset button between them that shows only
  while the value is away from its default. The arrow keys step the track and
  Shift takes ten steps; the readout opens into a field that takes a typed
  value (Enter takes it, Escape leaves it, anything that is not a number is
  marked and changes nothing); a double-click on the track or the label resets.
  Values that come to rest are written once, after a short settle, so a held
  key costs one write. Build a new numeric control on it, not a bare range
  input.
- **Toggle.** The track fills with the accent when on and the thumb slides
  across. Neither glows. `Switch` in `src/components/device_card.rs` fills the
  track and keeps a white thumb; the one in `settings_controls.rs` fills it at
  half strength and puts the full accent on the thumb.
- **Color picker.** A glowing swatch button expands into a floating
  `.color-picker-popover`.
- **Select.** `SilkSelect` (`src/components/silk_select.rs`) is the canonical
  dropdown: a trigger button plus a *portaled* option panel, with click-outside
  dismissal, scroll-close, Escape, arrow/Home/End keyboard navigation, and
  `listbox`/`option` ARIA. It exists because a native `<option>` popup cannot
  be themed on Linux and Firefox, and because cards are `overflow-hidden`, so
  an in-card dropdown must portal or it gets clipped. Give it an `aria-label`.
  Custom dropdowns share its look through `.select-silk-trigger`.
- **Filter chip.** `filter_chips()` in `src/style_utils.rs` builds the pill
  filters on Effects, Devices, and Media. Each chip sets `--glow-rgb`, and
  `.filter-chip-active` and `.filter-chip-inactive` tint from it.
- **Toast.** Call `toast_success`, `toast_error`, or `toast_info` from
  `src/toasts.rs`. The look is set on `.toast-host`, not on `:root`, because the
  toast library writes its own defaults to `:root` after our stylesheet.

### 12.4 Focus

Focus is a **glow ring, never a browser outline.** `:focus-visible` applies a 2px
ring in `--glow-focus` and a 12px bloom in `--glow-focus-soft` (cyan in dark,
purple in light).
`.glow-ring` pulses once on focus, then holds. This is universal: every focusable
element gets it for free from the base reset.

### 12.5 Phones and Touch

Below 768px (Tailwind's `md`, `48rem`) a bottom tab bar replaces the sidebar, and
a now-playing strip docks above it. Dialogs become a `BottomSheet`
(`src/components/bottom_sheet.rs`).

- **Clear the bottom edge.** Anything fixed there adds `--phone-nav-h`,
  `--phone-strip-h`, `--phone-strip-gap`, and `env(safe-area-inset-bottom)`.
- **Show what hover would reveal.** A control that appears on hover takes
  `touch-reveal`. An invisible control still responds to taps.
- **Give fingers room.** `touch-hit` grows a small control's target on every side,
  `touch-hit-y` only up and down for chips and tabs that sit side by side, and
  `touch-grab` widens a drag handle. None of them moves the layout.
- **One scroller owns the page.** It takes `page-scroll`. Scrollers inside it
  hand the swipe on to the page at their end; overlays do not.
- **Text fields are 16px**, or iOS zooms the page when one is focused.

---

## 13. Accessibility

- **Contrast.** `--text-primary`, `--text-secondary`, and `--text-tertiary` meet
  WCAG 2.1 AA for body text (4.5:1) on every solid surface in both themes (§3.2).
  Tertiary has little to spare on `--surface-active`: an `--accent-muted` wash over
  it takes tertiary to about 4:1, so text on a tinted active row uses
  `--text-secondary`.
- **Focus.** The glow ring (§12.4) is visible on every surface level, in both
  themes.
- **Reduced motion.** `prefers-reduced-motion` suppresses animation, ambient
  transitions, glass blur, and the noise overlay (§8.5).
- **Color is never the sole signal.** Category badges carry text labels, not just
  a color dot; status pairs an icon with its color.
- **Both themes ship.** Light mode is held to the same contrast and focus bar as
  dark.

---

## 14. Working in Luminary

Practical rules. Agents and contributors doing UI work should treat this section
as the checklist.

1. **Reference semantic tokens, never raw values.** No `oklch(...)` or `#hex` in
   component CSS or Leptos `style` attributes; use a Tier 2 token or a Tier 3
   Tailwind alias. Raw color in a component is drift.
2. **Stay on the scales.** Corners are `--radius-sm/md/lg/xl` (2/4/6/8px), pills
   `999px`, circles `50%`, nothing between. Spacing is the `--spacing-*` ramp
   (4/8/16/24/32px).
3. **Depth is luminance and borders.** No `box-shadow` for elevation, apart from
   the page header and floating elements (§6.3). Glows are color, not depth, and
   are fine.
4. **Colored glows go through `--glow-rgb`.** Set it with an `.accent-*` class,
   or inline from a `category_style()` triplet for dynamic color. Never spray raw
   `rgba()` triplets.
5. **Glass is for floating elements only.** Primary surfaces are solid. Default
   to `.glass-dense` or `.glass-subtle` (both solid); use real `.glass` only when
   translucency earns its cost.
6. **Both themes and a phone, every time.** Verify `[data-theme="light"]` and a
   width under 768px before a surface is done.
7. **Motion is rationed and optional.** One orchestrated entrance per view. Add
   every new continuous or entrance animation to the `prefers-reduced-motion`
   block (§8.5).
8. **Focus is a glow ring.** Never reintroduce `outline`.
9. **New tokens live in `tokens/`.** Add to `primitives.css` (Tier 1) and map
   into both theme blocks of `semantic.css` (Tier 2). Not `tailwind.config.js`;
   Tailwind v4 ignores it.
10. **Verify visually.** Surfaces are checked with `agent-browser` against this
    guide: token use, motion, elevation, empty states, component reuse.

When this guide and the shipped CSS disagree, the CSS is authoritative, and
fixing this guide is part of the task.

> **Where rules 1 and 4 stand today.** They are the target, not a description of
> the current tree. Raw `rgba()` triplets, hex literals, and the hardcoded accent
> triplet `225, 53, 255` are still common under `crates/hypercolor-ui/src/`; list
> them with `rg 'rgba\(' crates/hypercolor-ui/src`. New code follows the rules.

---

## 15. What Luminary Is and Is Not

- **It is the visual language and token system.** It is not a component library;
  component implementations live in `crates/hypercolor-ui/src/`.
- **It is dark-primary.** Light mode is a first-class complement, not a separate
  design and not the default.
- **It is the only visual vocabulary for Hypercolor surfaces.** New surfaces ship
  at the Luminary bar on the wave they land; there is no "make it pretty later"
  pass.
- **It governs application chrome, not effects.** LED effect color science is a
  different discipline with its own reference
  ([`docs/color-science-led-guide.md`](color-science-led-guide.md) and the
  `rgb-effect-design` skill). Do not apply Luminary tokens to effect output, or
  effect-gamut reasoning to UI chrome.

---

## Appendix A: Research Lineage

Luminary's decisions were informed by competitive analysis of:

- **Razer Synapse 3/4:** single-accent discipline, dark-only rationale, the
  Chroma Studio layer metaphor.
- **Linear:** LCH color space, three-variable theme generation, elevation through
  opacity.
- **Vercel Geist:** three-tier token architecture, semantic naming.
- **Arc Browser:** the scrim concept (UI as a frame for content), ambient color.
- **Raycast:** a bold singular accent, noise texture, keyboard-first focus.
- **Material Design 3:** the dark-theme elevation model (brighter is higher).
- **Radix Themes:** stepped color scales, class-based theme switching.

The SilkCircuit palette is Bliss's cross-project visual identity; Luminary is its
application to a real-time control surface.

## Appendix B: Token Naming Convention

Semantic token names follow `--{category}-{property}[-{variant}]`:

```
--surface-base      category=surface,  property=base
--text-primary      category=text,     property=primary
--border-subtle     category=border,   property=subtle
--accent-muted      category=accent,   property=muted
--ambient-glow      category=ambient,  property=glow
--glass-bg          category=glass,    property=bg
--status-success    category=status,   property=success
```

This keeps tokens grep-able, autocomplete-friendly, and self-documenting. Tier 3
Tailwind aliases intentionally shorten `text` and `border` to `fg` and `edge` to
avoid the `text-text-*` doubling (see §3.4).

---

*This guide supersedes `docs/design/19-luminary-design-system.md`, which now
redirects here. Keep it reconciled with `crates/hypercolor-ui/tokens/` and
`input.css`. A drifted style guide is worse than none.*
