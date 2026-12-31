# Hypercolor brand assets

The source of the visual identity. App icons, installer art, favicons, and social
images all derive from here.

## Layout

```
assets/brand/
├── source/      raw generated PNGs (gitignored, kept outside the repository)
├── master/      tight-cropped, alpha-correct, native-resolution masters
├── mask/        luminance masks for tinting the logo (see mask/README.md)
├── social/      the images GitHub displays for this repository
├── derived/     sized and format variants (gitignored, built)
├── gallery.html a page that shows every asset
└── build.py     builds master, mask, and derived
```

## Rebuilding

```bash
uv run assets/brand/build.py             # everything; needs source/
uv run assets/brand/build.py app-icon    # app icons, from master/
uv run assets/brand/build.py installer   # Windows installer art, from master/
uv run assets/brand/build.py tray        # tray icons, from master/
```

The three named stages work from a plain checkout. Each also copies its results into
`crates/hypercolor-app/icons/`, where Tauri reads them, so commit the changes
there. Of the tray icons, only the plain one for the macOS menu bar is copied. `just mac-icons` runs the first one.

No workflow runs this script. What ships is what is checked in.

## What lives where

- **`master/`** is the canonical artwork. Anything that needs a Hypercolor logo
  reads from here. Change it only by replacing a `source/` input and rebuilding.
- **`social/`** holds `hypercolor-social.png`, the 1280x640 social preview, and
  `hypercolor-banner.png`, the README header. GitHub has no API for the social
  preview, so upload it by hand under Settings, General, Social preview. When the
  masters change, rebuild and copy `derived/social/github-social.png` and
  `derived/social/readme-banner.png` here.
- **`derived/`** holds the app icon set, tray icons, favicons, Open Graph images,
  installer bitmaps, social avatars, and small web sizes. The full build does not
  copy the colored tray icons or favicons anywhere. Move those by hand into
  `crates/hypercolor-app/icons/tray/` and `crates/hypercolor-ui/assets/brand/`.

## Color palette

`build.py` draws with these. The UI's own tokens are in
[docs/DESIGN-SYSTEM.md](../../docs/DESIGN-SYSTEM.md).

| Color            | Hex       | Where                                     |
| ---------------- | --------- | ----------------------------------------- |
| Electric magenta | `#e135ff` | top petal                                 |
| Neon cyan        | `#80ffea` | lower-left petal                          |
| Coral pink       | `#ff6ac1` | lower-right petal                         |
| Void black       | `#0a0612` | background, a dark navy purple, not black |
