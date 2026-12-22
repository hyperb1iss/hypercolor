+++
title       = "The docs run Luminary"
description = "What the docs site takes from Hypercolor's design system, what it leaves in the app, and where each rule is written down."
weight      = 100
sort_by     = "weight"
+++

{{< img path="img/brand/lockup-horizontal-480.png" alt="Hypercolor wordmark" />}}

Luminary is Hypercolor's visual language: a dark, quiet interface that keeps the
attention on the lights. It was built for the web UI, and this docs site follows
the same rules with its own stylesheet.

This section is for people who want to change how the docs look. If you are
working on the web UI itself, read
[`docs/DESIGN-SYSTEM.md`](https://github.com/hyperb1iss/hypercolor/blob/main/docs/DESIGN-SYSTEM.md)
instead. It is the full specification, and it wins wherever these pages disagree
with it.

---

## Where things are

The docs site is built with Zola. It has no Tailwind, no Leptos, and no build
step beyond `zola serve`.

| Path | What it holds |
|---|---|
| `docs/sass/_variables.scss` | Every token, for both themes |
| `docs/sass/_components.scss` | Cards, buttons, callouts, badges, the hero |
| `docs/sass/_content.scss` | Headings, links, tables, and code in page text |
| `docs/sass/_nav.scss`, `_sidebar.scss` | Navigation |
| `docs/sass/_animations.scss` | Keyframes and the reduced-motion rule |
| `docs/templates/` | Page templates and shortcodes |

| Page | What it covers |
|---|---|
| [Token system](@/theme/tokens.md) | The names and values you can use |
| [Accent discipline](@/theme/accent-discipline.md) | Which color is allowed where |
| [Theming a component](@/theme/contributing.md) | How to add or change a style, and how to check it |

---

## What carries over from the app

- **Semantic color tokens.** The docs keep their own copy in `_variables.scss`
  under the same names, such as `--surface-base`, `--accent`, and
  `--text-secondary`.
- **One accent.** Purple is the only accent on navigation, buttons, and other
  interface parts.
- **Depth from brightness.** A higher surface is a lighter one in dark mode. The
  docs do not use drop shadows for depth.
- **Sharp corners.** 8px is the largest, apart from pills and circles.
- **Glass only on things that float**, such as the search dialog, the mobile
  drawer, and the navigation bar that content scrolls under.
- **Dark first, light complete.** `<html>` starts with `data-theme="dark"`, and
  `theme-toggle.js` restores the reader's own choice.
- **The noise overlay and the easing curves.**

## What stays in the app

- Tailwind classes, and the component classes in the app's `input.css`. Write the
  same idea in Sass.
- The app's token files. Copy a value into `_variables.scss`; do not import them.
- Live ambient color. In the app, `--ambient-hue` follows the running effect. The
  docs have no effect to follow, so it stays at `320`, which is purple.
- Per-category glows and the `--glow-rgb` property that drives them.

---

## Font loading

Satoshi, used for text and headings, loads from Fontshare. JetBrains Mono, used
for code, loads from Bunny Fonts. The `<head>` in `docs/templates/base.html` has
the `<link>` tags:

```html
<link rel="preconnect" href="https://fonts.bunny.net">
<link rel="preconnect" href="https://api.fontshare.com">
<link rel="preconnect" href="https://cdn.fontshare.com" crossorigin>
<link href="https://api.fontshare.com/v2/css?f[]=satoshi@1,2&display=swap" rel="stylesheet">
<link href="https://fonts.bunny.net/css?family=jetbrains-mono:400,500,600,400i" rel="stylesheet">
```

The app uses the same sources and also loads Sora, which the docs do not use. Keep
the families and hosts the same in both places, so the docs and the app look like
one product.
