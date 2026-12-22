# Effect screenshots

This directory is where card art for effects and faces is captured and reviewed.
Everything in it except this file is ignored by Git. The art that ships lives
elsewhere: a `cover.webp` beside the effect's `main.ts`, which the build embeds in
the HTML file.

## Where a card gets its picture

The daemon serves the first of these at `/api/v1/effects/<id>/cover`:

1. An override on this machine: `effects/screenshots/curated/<slug>/default.webp`
   in the daemon's data directory (`~/.local/share/hypercolor` on Linux). It reads
   that directory, not this one
2. The cover embedded in the effect's HTML
3. A frame the daemon captured by itself. It takes one when an effect without art
   has had the whole scene to itself for a few seconds

If there is none, the web UI shows a thumbnail it took from the live preview, or a
gradient in the color of the effect's category.

## Layout

```text
effects/screenshots/
├── drafts/<slug>/<variant>/rank-1.png    capture output, best frame first
├── drafts/sheets/                        output of just effect-sheet
└── curated/<slug>/<variant>.webp         output of just promote-screenshots
```

`<slug>` is the effect's name in lowercase with hyphens, such as `color-wave`.
`<variant>` is `default`, or the name of a preset in the same form.

## Make a cover

You need a running daemon with the effect installed. Capturing drives that daemon,
and with it any lights that are connected. It applies each effect in turn, then
clears every zone. It does not bring back what was playing.

```bash
just capture-screenshots --effect color-wave   # one effect and its presets
just browse-drafts                             # write drafts-browser.html to compare them
just sync-covers --effect color-wave --force   # drafts/…/default/rank-1.png to cover.webp
just effect-build color-wave                   # embed it
```

Leave out `--effect` to do them all. Then commit the `cover.webp` files.

- The ranking favors saturated frames with contrast. Look at the other ranks too.
  To use one of them, rename it to `rank-1.png`.
- `sync-covers` leaves existing covers alone unless you pass `--force`. Without a
  draft it falls back to `docs/static/img/effects/<slug>.webp`. `--dry-run` only
  prints what it would do. Note that `--effect` takes the folder name here.
- The built-in effects that show your screen are skipped on purpose, so nothing
  from your desktop ends up in published art. So are utility effects. An effect of
  your own that reads the screen is not recognized, so check its pictures.
- An effect that needs sound looks empty in a capture. Play something while it
  runs.
- For an effect that reacts to keys or touch, skip the daemon and take one frame of
  scripted input, three seconds in here:

  ```bash
  just effect-sheet fracture --cover 3 -o ../effects/screenshots/drafts/fracture/default/rank-1.png
  ```

Faces have their own command. It captures on two simulated displays, which
`just face-dev <name>` creates the first time you use it, and puts back the faces
they were showing. If a scene had changed a face, the one saved underneath it is
lost:

```bash
just capture-faces --face system-pulse
just sync-covers --effect system-pulse --force
```

`just promote-screenshots` converts every rank 1 draft to WebP in `curated/`. To try
one on your own cards without a rebuild, copy its folder into the override
directory above, and delete it there when you are done. While it exists you will
not see the cover that ships.

## Size

Covers travel inside every built file, so `sync-covers` scales them down to 960
pixels wide and saves WebP at quality 88. The build warns above 256 KB, and the
daemon ignores a cover above 1 MB. Full-size art for the website is in
`docs/static/img/effects/`.
