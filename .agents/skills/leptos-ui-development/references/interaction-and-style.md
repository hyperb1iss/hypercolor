# Interaction and Style

Popovers, drags, touch, animation, and theme scoping: the parts of the look that
break in ways a screenshot of the happy path will not show. The visual rules and
the tokens are in `docs/DESIGN-SYSTEM.md`. Paths are relative to
`crates/hypercolor-ui/`.

## Contents

- Popovers and menus
- Drags
- Touch
- Theme scoping
- Ambient hue
- Animation
- Browser tests

## Popovers and menus

Cards clip their children. A menu rendered inside one is cut off at the card
edge, so it has to portal to the document body:

1. Use `SilkSelect` when the job is "pick one of these". It portals, positions
   itself, and handles the keyboard. Give it an `aria-label`; its trigger text is
   the current value, which does not name the field.
2. For a custom panel, use `Portal` with `dropdown_panel_style` for the position
   and `ControlDropdownDismissHandlers` for closing, both from
   `src/components/control_panel/mod.rs`.

Outside presses close a popover on `pointerdown`, in the capture phase, never on
`mousedown`. Drag surfaces cancel `pointerdown`, which suppresses the
compatibility `mousedown` even for a real mouse, and a touch sends one only after
the finger lifts. A portaled panel is not a DOM descendant of its trigger, so the
hit test has to name both.

`Modal` (`src/components/modal.rs`) owns Escape, the focus trap, and giving focus
back. Its trap skips elements with a negative `tabindex`, so a roving-tabindex
group works inside it. Do not write a second trap.

## Drags

Every drag, resize, and press-and-hold uses `PointerGesture`
(`src/pointer_gesture.rs`). Its module docs state the model. The parts people get
wrong:

- Capture the pointer on the element that was pressed. Capturing on an ancestor
  swallows the clicks meant for the child.
- Only the pointer that started the drag may move or end it. A second finger is
  ignored.
- A release commits. A `pointercancel` or a lost capture puts back what was there
  before the press.
- Give the surface `touch-action: none`, or the browser turns the drag into a
  scroll and cancels it.
- Call `suppress_press_defaults`, which cancels the press for mouse and pen only.
  Cancelling a touch press breaks double-tap.

## Touch

The phone layout starts below 768px (`md`). Style with `max-md:`. Use
`viewport::is_phone_layout()` when the other layout must not mount, because a
hidden preview still streams frames.

| Class | Put it on |
| ----- | --------- |
| `touch-reveal` | A control that appears on hover, so it shows on a touch screen |
| `touch-hit` | A small control, to give it a finger-sized target. The element must be positioned |
| `touch-hit-y` | The same for chips and tabs that sit side by side |
| `touch-grab` | A drag handle or splitter |
| `page-scroll` | The page's own scroll container, and only that one |

- Put `:hover` rules in `input.css` inside `@media (hover: hover)`. Otherwise a
  tap leaves the control stuck in its hover look. An invisible control is still
  tappable, so never hide one with opacity alone.
- A scroller nested in the page keeps the default overscroll and hands the swipe
  on to the page. Overlays contain it.
- Text fields are 16px on phones, or iOS zooms the page on focus.
- Anything fixed to the bottom edge clears the tab bar and the now-playing strip:
  `--phone-nav-h`, `--phone-strip-h`, `--phone-strip-gap`, and
  `env(safe-area-inset-bottom)`.
- A phone dialog is a `BottomSheet` (`src/components/bottom_sheet.rs`).

## Theme scoping

The preview cabinet and the layout canvas are dark in both themes. Text on them
that reads page tokens turns near-black in the light theme and disappears.

Put `data-theme="dark"` on the overlay. Then read the semantic variables
directly, as in `text-[var(--text-primary)]`. A Tailwind alias such as
`text-fg-primary` is resolved at the document root, so it ignores the scope and
keeps the page's color.

Device colors were picked to read on black. Do not put one as text on a themed
surface.

## Ambient hue

The app root samples the canvas and publishes one slow-moving hue
(`src/ambient.rs`). Bind it where it is painted:

```rust
<div class="ambient-scroll" style:--ambient-hue=crate::ambient::hue_style()>
```

Never write it to the document element. That restyles the whole page on every
change. Keep the publish interval and the deadband as they are, since CSS does
the smoothing between values.

## Animation

- Give a new entrance class `backwards` fill, not `both`. A finished `both`
  animation keeps its transform, which makes the element the containing block for
  fixed children and holds a compositor layer.
- Keyframes fade, scale, and lift. Never center or place an element in them: that
  shifts a popover away from the position its style computed.
- `animate-enter-sheet` has no fill at all, because the drag moves the sheet with
  an inline transform.
- Stagger with `animate-enter-up stagger-N`, clamped to 12.
- Add every new animation class to the reduced-motion block at the end of
  `input.css`.

## Browser tests

Playwright specs live in `e2e/tests/`. Controls animate in, and until that ends
their transforms extend the scroll range and move under the pointer. A test that
measures or drags first waits for the real animations, by awaiting
`getAnimations()` on the element and its ancestors (`openControls` in
`e2e/tests/control-fixture.mjs` shows how). Do not turn animations off or sleep.
