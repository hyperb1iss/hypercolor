+++
title = "Token system"
description = "Every color, radius, motion, and glow token, with its dark and light values, and where the docs and the app differ."
weight = 10
+++

A token is a named CSS value, such as `--surface-base`. Components use the name, and the theme decides the value, so switching between dark and light changes one attribute on the page. The docs site and the web UI use the same names and, except where this page says otherwise, the same values.

The CSS is the source of truth. If this page disagrees with it, this page is wrong.

```
crates/hypercolor-ui/tokens/primitives.css   Tier 1: raw OKLCH primitives
crates/hypercolor-ui/tokens/semantic.css     Tier 2: intent-mapped, swapped per theme
docs/sass/_variables.scss                    Docs theme port of Tier 1 + Tier 2
```

---

## Architecture

Tokens come in tiers, and only Tier 2 changes with the theme.

```
Tier 1  Primitive    Raw OKLCH values. Constant across themes.
                     Declared under @theme in primitives.css (app) or as SCSS
                     variables + CSS custom properties in _variables.scss (docs).
                     Components never reference these directly.

Tier 2  Semantic     Intent-mapped tokens. Swapped per theme via [data-theme].
                     Components reference these: var(--surface-base) not var(--color-void-1).

Tier 3  Utilities    Tailwind utility classes in the app (bg-surface-base, text-fg-primary).
                     In the docs theme, components reference Tier 2 CSS vars directly;
                     there is no Tailwind build step.
```

The theme is an attribute on `<html>`: `data-theme="dark"` (the default) or `data-theme="light"`. The docs site remembers the reader's choice in `localStorage` under `theme`. The app uses `hc-theme`, so the two do not share a setting.

---

## 💜 Tier 1: Primitives

### Neutral scales

The neutral ramps carry a violet undertone (hue 280), so the interface never looks plain gray. `void` is for dark surfaces and `cloud` is for light ones. Brighter steps carry less violet.

The app declares these ramps in `primitives.css`. The docs Sass has no ramp variables; it writes the same values straight into its surface tokens.

| Step | `--color-void-N` (dark) | `--color-cloud-N` (light) |
|------|-------------------------|---------------------------|
| 1 | `oklch(0.110 0.020 280)` | `oklch(0.985 0.005 280)` |
| 2 | `oklch(0.130 0.018 280)` | `oklch(0.960 0.008 280)` |
| 3 | `oklch(0.155 0.016 280)` | `oklch(0.930 0.010 280)` |
| 4 | `oklch(0.185 0.014 280)` | `oklch(0.890 0.012 280)` |
| 5 | `oklch(0.220 0.012 280)` | `oklch(0.840 0.014 280)` |
| 6 | `oklch(0.280 0.010 280)` | `oklch(0.780 0.016 280)` |

### SilkCircuit accent palette

Interface parts and status messages use these through semantic tokens (`--accent`, `--status-*`). Use one directly only when the hue itself is the information, as in a chart or a code sample.

| Token | OKLCH | Role |
|-------|-------|------|
| `--color-purple` | `oklch(0.65 0.30 320)` | Primary accent |
| `--color-purple-hover` | `oklch(0.70 0.30 320)` | Accent hover |
| `--color-purple-light` | `oklch(0.58 0.28 320)` | Light-mode accent base |
| `--color-cyan` | `oklch(0.88 0.18 175)` | Interactive focus (dark mode) |
| `--color-coral` | `oklch(0.72 0.22 350)` | Audio and display categories; inline code in the docs |
| `--color-yellow` | `oklch(0.93 0.15 105)` | Warnings, attention |
| `--color-green` | `oklch(0.85 0.22 155)` | Success |
| `--color-red` | `oklch(0.68 0.22 25)` | Error, danger |
| `--color-blue` | `oklch(0.72 0.12 260)` | Info |

`--color-purple-hover` and `--color-purple-light` exist only in the app. In light mode the docs also darken two of these so they stay readable as text: `--color-cyan` becomes `oklch(0.58 0.13 195)` and `--color-coral` becomes `oklch(0.55 0.20 350)`. The app keeps the whole palette the same in both themes.

### Motion

These are the only easings and durations. The docs also have them as Sass variables (`$ease-silk`, `$duration-fast`, and so on).

| Token | Value |
|-------|-------|
| `--ease-silk` | `cubic-bezier(0.4, 0, 0.2, 1)` |
| `--ease-spring` | `cubic-bezier(0.34, 1.56, 0.64, 1)` |
| `--ease-out` | `cubic-bezier(0, 0, 0.2, 1)` |
| `--duration-fast` | `120ms` |
| `--duration-normal` | `200ms` |
| `--duration-slow` | `400ms` |

### Radii

8px is the largest corner. Pills use `999px` and circles use `50%`.

| Token | Value |
|-------|-------|
| `--radius-sm` | `2px` |
| `--radius-md` | `4px` |
| `--radius-lg` | `6px` |
| `--radius-xl` | `8px` |
| `--radius-pill` | `999px` (docs only) |

### Spacing

App only. The docs have no spacing tokens, so write pixels there and keep to the same steps.

| Token | Value |
|-------|-------|
| `--spacing-xs` | `4px` |
| `--spacing-sm` | `8px` |
| `--spacing-md` | `16px` |
| `--spacing-lg` | `24px` |
| `--spacing-xl` | `32px` |

### Typography

Satoshi loads from Fontshare and JetBrains Mono from Bunny Fonts. See [Font loading](@/theme/_index.md#font-loading).

| Token | Stack |
|-------|-------|
| `--font-sans` | `'Satoshi', 'Inter', system-ui, -apple-system, sans-serif` |
| `--font-mono` | `'JetBrains Mono', 'Fira Code', 'SF Mono', ui-monospace, monospace` |
| `--font-display` | `'Satoshi', system-ui, sans-serif` |

Base font size is `112.5%` (18px). Mono runs with ligatures off (`font-feature-settings: 'liga' 0`). Sans uses stylistic sets `cv02 cv03 cv04 cv11` globally.

---

## Tier 2: Semantic tokens

These are the tokens components use. A token whose value depends on the theme is set in both theme blocks. A few that do not, such as `--glass-blur` and `--ambient-hue`, are set once.

### Surfaces

Surfaces say how high something sits. In dark mode, higher and more active surfaces are brighter. In light mode, cards are white and interactive states get darker.

| Token | Dark | Light | Use |
|-------|------|-------|-----|
| `--surface-base` | `oklch(0.110 0.020 280)` | `oklch(0.985 0.005 280)` | Page background |
| `--surface-raised` | `oklch(0.130 0.018 280)` | `oklch(0.960 0.008 280)` | Sidebar, header |
| `--surface-overlay` | `oklch(0.155 0.016 280)` | `white` | Cards, panels |
| `--surface-sunken` | `oklch(0.185 0.014 280)` | `oklch(0.930 0.010 280)` | Inputs, wells |
| `--surface-hover` | `oklch(0.220 0.012 280)` | `oklch(0.890 0.012 280)` | Hover states |
| `--surface-active` | `oklch(0.280 0.010 280)` | `oklch(0.840 0.014 280)` | Pressed, selected |

### Text

Text is never pure white or pure black. Tertiary is for placeholders, disabled controls, and labels that repeat something said elsewhere. In the docs it is too faint on `--surface-active`, so use secondary on pressed and selected rows.

| Token | Dark | Light |
|-------|------|-------|
| `--text-primary` | `oklch(0.96 0.01 280)` | `oklch(0.18 0.02 280)` |
| `--text-secondary` | `oklch(0.68 0.03 280)` | `oklch(0.42 0.03 280)` |
| `--text-tertiary` | `oklch(0.52 0.04 280)` | `oklch(0.58 0.02 280)` |
| `--text-inverse` | `oklch(0.110 0.020 280)` | `oklch(0.985 0.005 280)` |

These are the docs' values. The app makes two of them stronger, so that tertiary text stays readable on every surface: `--text-secondary` is `oklch(0.75 0.025 280)` in dark and `oklch(0.38 0.03 280)` in light, and `--text-tertiary` is `oklch(0.66 0.035 280)` and `oklch(0.445 0.025 280)`.

### Borders

Dark borders are translucent white and light borders are translucent black.

| Token | Dark | Light |
|-------|------|-------|
| `--border-subtle` | `oklch(1 0 0 / 0.10)` | `oklch(0 0 0 / 0.10)` |
| `--border-default` | `oklch(1 0 0 / 0.16)` | `oklch(0 0 0 / 0.16)` |
| `--border-strong` | `oklch(1 0 0 / 0.22)` | `oklch(0 0 0 / 0.24)` |
| `--border-focus` | `oklch(0.88 0.18 175 / 0.40)` (cyan) | `oklch(0.65 0.30 320 / 0.50)` (purple) |

Focus is cyan in dark mode and purple in light mode on purpose.

### Accent

The light accent is a little darker and less saturated, so it is comfortable to read on a bright page.

| Token | Dark | Light |
|-------|------|-------|
| `--accent` | `oklch(0.65 0.30 320)` | `oklch(0.58 0.28 320)` |
| `--accent-hover` | `oklch(0.70 0.30 320)` | `oklch(0.52 0.28 320)` |
| `--accent-muted` | `oklch(0.65 0.30 320 / 0.12)` | `oklch(0.58 0.28 320 / 0.10)` |
| `--accent-subtle` | `oklch(0.65 0.30 320 / 0.06)` | `oklch(0.58 0.28 320 / 0.05)` |

### Status

Status colors are darker in light mode so they stay readable.

| Token | Dark | Light |
|-------|------|-------|
| `--status-success` | `oklch(0.85 0.22 155)` | `oklch(0.55 0.18 155)` |
| `--status-error` | `oklch(0.68 0.22 25)` | `oklch(0.55 0.22 25)` |
| `--status-warning` | `oklch(0.93 0.15 105)` | `oklch(0.58 0.14 85)` |
| `--status-info` | `oklch(0.72 0.12 260)` | `oklch(0.50 0.12 260)` |

### Glass (Prism)

Glass is a blurred, translucent background for things that float over content. Do not use it on the page, cards, or the desktop sidebar.

| Token | Dark | Light |
|-------|------|-------|
| `--glass-bg` | `oklch(0.13 0.02 280 / 0.70)` | `oklch(0.98 0.005 280 / 0.70)` |
| `--glass-bg-dense` | `oklch(0.13 0.02 280 / 0.85)` | `oklch(0.98 0.005 280 / 0.85)` |
| `--glass-blur` | `12px` | `12px` |
| `--glass-saturate` | `1.15` | `1.15` |
| `--glass-border` | `oklch(1 0 0 / 0.06)` | `oklch(0 0 0 / 0.08)` |

### Glows

Use these for glows instead of writing a color with an alpha value.

| Token | Dark | Light |
|-------|------|-------|
| `--glow-accent` | `oklch(0.65 0.30 320)` | `oklch(0.58 0.28 320)` |
| `--glow-accent-50` | `oklch(0.65 0.30 320 / 0.5)` | `oklch(0.58 0.28 320 / 0.5)` |
| `--glow-accent-70` | `oklch(0.65 0.30 320 / 0.7)` | `oklch(0.58 0.28 320 / 0.7)` |
| `--glow-accent-80` | `oklch(0.65 0.30 320 / 0.8)` | `oklch(0.58 0.28 320 / 0.8)` |
| `--glow-focus` | `oklch(0.88 0.18 175 / 0.30)` | `oklch(0.58 0.28 320 / 0.35)` |
| `--glow-focus-soft` | `oklch(0.88 0.18 175 / 0.15)` | `oklch(0.58 0.28 320 / 0.18)` |
| `--selection-bg` | `oklch(0.65 0.30 320 / 0.25)` | `oklch(0.58 0.28 320 / 0.22)` |

### Ambient reactivity

`--ambient-hue` tints borders, scrollbars, and glows. In the app it follows the running effect. In the docs it stays at `320`, which is purple. The values below are the docs' own.

| Token | Dark | Light |
|-------|------|-------|
| `--ambient-hue` | `320` | Same |
| `--ambient-glow` | `oklch(0.65 0.20 var(--ambient-hue) / 0.08)` | `oklch(0.58 0.15 var(--ambient-hue) / 0.06)` |
| `--ambient-border` | `oklch(0.65 0.20 var(--ambient-hue) / 0.15)` | `oklch(0.58 0.15 var(--ambient-hue) / 0.12)` |
| `--ambient-tint` | `oklch(0.65 0.20 var(--ambient-hue) / 0.04)` | `oklch(0.58 0.15 var(--ambient-hue) / 0.03)` |
| `--scrollbar-thumb` | `oklch(0.65 0.10 var(--ambient-hue) / 0.18)` | `oklch(0 0 0 / 0.12)` |
| `--scrollbar-hover` | `oklch(0.65 0.12 var(--ambient-hue) / 0.32)` | `oklch(0 0 0 / 0.24)` |

The app reaches the same colors a different way. It sets the lightness, chroma, and alpha per theme (`--ambient-l`, `--ambient-c`, `--ambient-glow-alpha`, and their siblings) and lets each element that paints the tint combine them with its own hue. See `crates/hypercolor-ui/tokens/semantic.css`.

### Noise

A faint noise texture covers the page through `body::after`. It is removed for readers who prefer reduced motion.

| Token | Dark | Light |
|-------|------|-------|
| `--noise-opacity` | `0.014` | `0.006` |

### Brand stage

The deep violet background behind the logo and the home page hero. The light values exist only in the docs.

| Token | Dark | Light |
|-------|------|-------|
| `--brand-stage-inner` | `oklch(0.250 0.130 295)` | `oklch(0.92 0.06 300)` |
| `--brand-stage-outer` | `oklch(0.100 0.020 285)` | `oklch(0.985 0.005 280)` |

`--gradient-brand-stage` composes these as `radial-gradient(ellipse at center top, var(--brand-stage-inner) 0%, var(--brand-stage-outer) 70%)`.

---

## Using tokens in the docs theme

Use the semantic tokens in your Sass. A raw `oklch()` value does not change with the theme, so it is wrong in one of them.

```scss
// Correct
.my-component {
  background: var(--surface-raised);
  border: 1px solid var(--border-subtle);
  color: var(--text-primary);
}

// Wrong: does not swap with theme, hardcodes dark values
.my-component {
  background: oklch(0.130 0.018 280);
  border: 1px solid oklch(1 0 0 / 0.10);
  color: oklch(0.96 0.01 280);
}
```

For glows, use the glow tokens:

```scss
// Correct
.my-card:hover {
  box-shadow: 0 0 12px var(--glow-accent-50);
}

// Wrong
.my-card:hover {
  box-shadow: 0 0 12px oklch(0.65 0.30 320 / 0.5);
}
```

The steps for adding a component or a token, and for checking both themes, are in [Theming a component](@/theme/contributing.md). Which color is allowed where is in [Accent discipline](@/theme/accent-discipline.md).
