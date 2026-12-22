# See what your build draws

How to look at the web UI, the canvas, an effect, or a display face while you
work on Hypercolor from a checkout.

If Hypercolor is already running on this machine, everything here that talks to
port 9420 talks to that one, and changes its lights. Two daemons cannot share the
port or the devices, so stop the installed one before you start your own with
`just dev`. On Linux you can also start a
[private daemon](../../.agents/skills/running-hypercolor/references/private-daemon.md)
beside it, which drives no lights. That is the best place for the face and artwork
commands below.

## Pick a view

| You are changing | Look at it with | Needs a daemon |
| --- | --- | --- |
| The web UI | `just dev`, or `just ui-dev` beside a running daemon | Yes |
| The compositor, layers, or a scene | The dashboard preview, or `hypercolor effects capture` | Yes |
| An effect, by itself | `just effect-sheet NAME` | No |
| A display face | `just face-dev NAME`, then `/preview` in the web UI | Yes |

## The web UI

```bash
just dev         # a daemon and the UI dev server together
just ui-dev      # the UI dev server only, against a daemon on :9420
just ui-dev 9431 # on another port, beside someone else's dev server
```

Open `http://127.0.0.1:9430`. The page reloads when you save. `just dev` also
prints a link that ends in `#` and a long code. Use that one to change the
protected capture settings, such as screen capture and keyboard input.

The page at `http://localhost:9420` is not the dev server. The daemon serves the
last production build there, so run `just ui-build` before you judge anything on
that port. A build older than a week logs a warning when the daemon starts.

## The canvas

The dashboard shows the canvas as the compositor finished it. To save what is
rendering right now:

```bash
hypercolor effects capture -o canvas.png
hypercolor effects capture -o wave.png --frames 6 --interval-ms 200
```

The second command writes one file per frame, which is the way to judge motion.

## An effect

`just effect-sheet` builds an effect, plays it in headless Chromium, and saves a
contact sheet: the canvas on top, and what a device's LEDs would sample from it
underneath. It never contacts a daemon.

```bash
just effect-sheet fracture --device huntsman
```

[The effect dev workflow](../content/effects/dev-workflow.md) covers its options
and the loop for running an effect on real lights.

## A display face

`just face-dev` builds a face, puts it on a simulated round screen and a simulated
strip, and does it again on every save. It takes those screens over: a simulated
display you already have with the same size and shape (480x480 round, or 960x160),
or with the name `Face Dev Round` or `Face Dev Strip`, is used as it is, and each build replaces the face and settings saved on it. If you
want to keep those, run it against a private daemon.

```bash
just face-dev system-pulse
```

It uses the daemon on `http://127.0.0.1:9420`, unless `HYPERCOLOR_URL` names another.

To watch a screen, find its ID and open its preview. Without `?display=`, the page
picks the first display:

```bash
curl -s http://127.0.0.1:9420/api/v1/displays | jq '.data.items[] | {id, name}'
```

```text
http://127.0.0.1:9430/preview?display=<id>
```

Your browser cannot reach a private daemon. Use `just capture-faces` there, as
described below.

A simulated display draws only while someone is watching. If you ask
`GET /api/v1/displays/{id}/frame` for a picture with no preview open, it answers
404.

## Card artwork

The pictures on effect cards come from a running daemon, and taking them disturbs
it. `just capture-screenshots` applies each effect in turn to the primary zone, then
clears the lighting of every zone, and does not put back what was playing. Run it on
a private daemon, or in a scene you made for it and delete afterwards.

```bash
just capture-screenshots --effect borealis  # leave the flag off to do them all
just browse-drafts                          # a page for comparing the drafts
just sync-covers --effect borealis --force  # save the draft as the effect's cover
```

`just capture-faces --face system-pulse` does the same job for faces. It needs the two
displays that `just face-dev` creates, so run that first. Afterwards it saves the face
each display was showing as that display's own face. If a scene was covering a different
one, that one is lost.

Both capture commands take `--daemon URL` to work on another daemon.

[Adding an effect](../content/contributing/adding-an-effect.md) covers what the
cover has to look like.
