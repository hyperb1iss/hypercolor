+++
title = "Theming a component"
description = "Add or change a docs style: use tokens, support both themes, respect reduced motion, and check the result."
weight = 30
+++

This page is for changing how the docs site looks. The styles are Sass files in
`docs/sass/`, and most components live in `_components.scss`.

Run the site while you work. It reloads when a file changes:

```bash
cd docs
zola serve
```

---

## Use tokens, not raw colors

A raw `oklch()` or hex value is right in one theme and wrong in the other. Use
the named tokens, which change with the theme.

**Do not do this:**

```scss
.my-panel {
  background: oklch(0.155 0.016 280);
  border: 1px solid oklch(1 0 0 / 0.10);
  color: oklch(0.96 0.01 280);
}
```

**Do this instead:**

```scss
.my-panel {
  background: var(--surface-overlay);
  border: 1px solid var(--border-subtle);
  color: var(--text-primary);
}
```

[Token system](@/theme/tokens.md) lists every token with its values. For a tint
that has no token, mix one: `color-mix(in oklab, var(--accent) 14%, transparent)`.

The existing Sass still has some raw colors, mostly in the hero and the brand
gradient. The black shade behind dialogs and the thin white highlight on card
edges are the same in both themes on purpose. Please don't add others.

---

## Color, depth, and glass

- **Purple is the only accent** on links, buttons, navigation, and card titles.
  Other colors carry a meaning, such as a warning. See
  [Accent discipline](@/theme/accent-discipline.md).
- **Show depth with a brighter surface and a thin border.** Do not add a drop
  shadow for it. `box-shadow` is fine for a colored glow.
- **Use glass only on something that content passes behind.** Everything else is
  solid.

| Element | Background |
|---|---|
| Navigation bar, footer | `--glass-bg` with `@include glass` |
| Mobile drawer, search dialog | `--glass-bg-dense` with `@include glass-dense` |
| Desktop sidebar | Solid `--surface-raised` |
| Cards and panels | Solid `--surface-overlay` |

---

## Hover and press

Cards brighten and glow on hover. They do not lift. On press they shrink a
little. `.feature-card` in `_components.scss` is the one to copy:

```scss
.my-card {
  background: var(--surface-overlay);
  border: 1px solid var(--border-subtle);
  border-radius: $radius-lg;
  transition:
    border-color var(--duration-normal) var(--ease-silk),
    box-shadow var(--duration-slow) var(--ease-silk),
    transform var(--duration-fast) var(--ease-spring);

  &:hover {
    border-color: var(--ambient-border);
    filter: brightness(1.06);
    box-shadow: 0 0 24px var(--ambient-glow);
  }

  &:active {
    transform: scale(0.97);
  }
}
```

Keyboard focus is already covered: `_base.scss` draws the same ring on every
focused element. Don't remove it, and check that nothing clips it.

---

## Motion

Use motion to show that something arrived or changed. One staggered entrance per
page section is enough.

| Token | Use |
|---|---|
| `--ease-spring` | Things you press: buttons and toggles |
| `--ease-silk` | Fades, panels opening, hover changes |
| `--ease-out` | Things leaving |

The durations are `--duration-fast` (120ms), `--duration-normal` (200ms), and
`--duration-slow` (400ms).

Readers can ask their system for less motion. A rule at the end of
`_animations.scss` turns off every animation, transition, and blur for them, so
your component is covered without extra work. Make sure it still makes sense
when nothing moves.

---

## Spacing and corners

For corners use `$radius-sm` (2px), `$radius-md` (4px), `$radius-lg` (6px), or
`$radius-xl` (8px). Use `$radius-pill` for pills and `50%` for circles.

There are no spacing tokens in the docs. Write pixels, and keep to 4, 8, 16, 24,
and 32 where you can.

---

## Adding a token

1. Add it to `:root` in `docs/sass/_variables.scss` with its dark value.
2. If the light theme needs a different value, add that under
   `[data-theme="light"]`. A color almost always does. A token that is missing
   there keeps its dark value on a bright page.
3. Use it as `var(--my-token)`, and add it to
   [Token system](@/theme/tokens.md).

If the token exists in the app, copy its name and values from
`crates/hypercolor-ui/tokens/semantic.css`.

---

## Before you open a pull request

Switch themes with the button in the navigation bar and look at your change in
both. Then check:

- [ ] Small gray text is readable in light mode.
- [ ] Every color and glow comes from a token.
- [ ] Purple is the only accent on interface parts.
- [ ] There is no new drop shadow, and glass only where content passes behind.
- [ ] Hovering, pressing, and tabbing to it all look right.
- [ ] It works at phone width.
- [ ] `zola check --skip-external-links` passes in `docs/`.
