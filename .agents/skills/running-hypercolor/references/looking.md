# Looking at the result

Every command that talks to a daemon talks to the one on `127.0.0.1:9420`. To aim
it at a private one, prefix it with `nsenter` as in `private-daemon.md`.

After you save a picture, open it and look. A black PNG is still a PNG.

## One effect, no daemon

```bash
just effect-sheet fracture --device huntsman
```

Builds the effect, plays it in headless Chromium, and writes one contact sheet under
`effects/screenshots/drafts/sheets/`: the canvas on top, and what the LEDs sample
from it below. `--set key=value` sets a control and `-o` names the file. The options
are listed at the top of `sdk/scripts/effect-sheet.ts`.

Chromium is not Servo. An effect that works here can still fail in the daemon, so
finish with a run there.

## The canvas

```bash
hypercolor effects capture -o canvas.png
hypercolor effects capture -o motion.png --frames 6 --interval-ms 200
```

Judge motion from several frames. A capture wakes a renderer that was idle. If it
says no frame has been rendered yet, nothing is applied. If the response carries
`X-Canvas-Fresh: 0`, no new frame arrived in time and the picture is an old one:
check `hypercolor status` for a paused or stuck loop.

A canvas that looks right while the lights look wrong points at the layout or the
driver, not the effect.

## The web UI

Chromium comes from the e2e package. Once per checkout, run `just e2e-install` and
`just e2e-browsers`. Then, from `e2e/`:

```bash
npx playwright screenshot --viewport-size=1440,900 --wait-for-timeout=5000 http://127.0.0.1:9420/studio studio.png
npx playwright screenshot --viewport-size=390,844 --wait-for-timeout=5000 http://127.0.0.1:9420/studio studio-phone.png
```

- The wait matters. The page is WebAssembly and fills in over a WebSocket, so an
  immediate screenshot shows a loading state.
- `:9420` serves the last `just ui-build`. Use `:9430` to see what Trunk just built.
- The routes are in `crates/hypercolor-ui/src/app.rs`.
- To click or type first, write a short Playwright script. `e2e/tests/` has examples,
  and `e2e/tests/helpers.mjs` has the shared steps.
- **On the user's daemon, open pages but do not click.** Clicking an effect applies it
  to the room.

## The TUI

It needs a real terminal, and tmux provides one:

```bash
tmux -L hypercolor-look -f /dev/null new-session -d -x 160 -y 48 'hypercolor tui'
sleep 3
tmux -L hypercolor-look capture-pane -p
tmux -L hypercolor-look send-keys '?'
tmux -L hypercolor-look capture-pane -p
tmux -L hypercolor-look kill-server
```

- `-L` gives you a tmux server of your own, so `kill-server` cannot end the user's
  sessions. Inside a namespace, use another new name there, or tmux joins the
  server you started outside.
- `capture-pane -p -e` keeps the colors, as escape codes.
- Text shows layout, focus, and content. It cannot show the canvas preview the way a
  terminal with image support draws it, so that needs a person or a real terminal
  window.
- Use `hypercolor tui`, not `just tui`, which starts a daemon when it finds none.

Layout logic is better proved with the `TestBackend` tests in
`crates/hypercolor-tui/tests/`.

## A display face

A simulated display renders only while a client subscribes to its `display_preview`
topic. Until then its frame endpoint answers 404, even though the face was assigned.
The UI's preview page subscribes for you:

```bash
npx playwright screenshot --viewport-size=480,480 --wait-for-timeout=8000 'http://127.0.0.1:9420/preview?display=DISPLAY_ID' face.png
```

Allow several seconds, because a face starts its own Servo page. `just face-dev NAME`
builds a face and puts it on a round and a wide simulator.
`docs/content/effects/display-faces.md` covers the rest.

## Pictures that ship with the project

- **Effect cards**: `just capture-screenshots --effect NAME`, then
  `just sync-covers --effect NAME --force`. Without `--force` an existing cover is
  kept. The capture takes over the daemon it reaches and does not restore the scene.
- **Face cards**: `just capture-faces --face NAME`, after `just face-dev` has created
  the simulators.
- **Documentation screenshots** live in `docs/static/img/ui/` and
  `docs/static/img/tui/`. Take them from a private daemon with invented device names,
  never from someone's rig. The root README shows its own 1440x900 PNG copies from
  `docs/images/`, so retake those at the same time.

An audio effect looks almost dead in silence. Capture it with music playing, and
check `hypercolor diagnose --check input` first.
