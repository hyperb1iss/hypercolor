+++
title = "Accent discipline"
description = "Purple is the only accent on interface parts. How to tell an interface part from content, and what the other colors are for."
weight = 20
+++

Electric purple is the only accent color on Hypercolor's interface parts. The
other SilkCircuit colors each mean something, so they appear only where that
meaning applies. This page covers how the rule works on the docs site. The app
follows the same one, described in
[`docs/DESIGN-SYSTEM.md`](https://github.com/hyperb1iss/hypercolor/blob/main/docs/DESIGN-SYSTEM.md)
§4.

## Interface or content?

Ask what the color tells the reader.

- **An interface part** helps people move around or act: links, the navigation
  bar, the sidebar, the table of contents, buttons, card titles, hover borders.
  These use purple.
- **Content** carries information of its own: a warning, an HTTP method, a piece
  of code. These may use the color that matches the meaning.

A card about an audio effect still has a purple title. If it needs to say "audio",
it does so with a coral badge.

## What each color is for

| Color | Where the docs use it |
| ----- | --------------------- |
| Purple (`--accent`) | Every interface part, and the `PATCH` badge |
| Cyan (`--color-cyan`) | `tip` callouts and the `GET` badge |
| Coral (`--color-coral`) | Inline code |
| Yellow (`--status-warning`) | `warning` callouts and the `PUT` badge |
| Green (`--status-success`) | `success` callouts and the `POST` badge |
| Red (`--status-error`) | `danger` callouts and the `DELETE` badge |
| Blue (`--status-info`) | `info` callouts |

The exceptions on interface parts:

- **Keyboard focus is cyan in dark mode**, so it stands out against purple. In
  light mode it is purple. Use `--border-focus` for the outline and
  `--glow-focus-soft` for the glow; both change with the theme.
- **The brand gradient** on the Hyper half of the wordmark and on the hero title
  runs purple, cyan, purple. The hero's main button runs purple to coral. Do not
  copy either onto anything else.

## Which purple

| Token | Use |
| ----- | --- |
| `--accent` | Active states, labels, borders |
| `--accent-hover` | The brighter hover color |
| `--accent-muted` | The background of something selected |
| `--accent-subtle` | The background of something hovered |
| `--glow-accent-50` | A soft glow around text or a border |

For a tint at some other strength, mix it from a token so it still follows the
theme:

```scss
background: color-mix(in oklab, var(--status-warning) 8%, transparent);
```

## Checking your change

- [ ] Links, navigation, the sidebar, and the table of contents are purple when
      hovered and when active.
- [ ] Card titles and icons are purple, whatever the card is about.
- [ ] Callouts and badges take their color from a token in the table above.
- [ ] Focus uses the two focus tokens.
- [ ] No new `oklch()`, hex, or `rgba()` color sits in a component rule.

## Effect categories

Effect categories have colors too, and the app uses them on badges and card
glows. If you need one in the docs, take it from `category_style()` in
`crates/hypercolor-ui/src/style_utils.rs`, which is the only list. The category
color belongs on the badge and nowhere else.
