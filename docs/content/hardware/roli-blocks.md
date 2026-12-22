+++
title = "ROLI Blocks"
description = "Light ROLI Lightpads and LUMI Keys, and let effects react to your touch, through the blocksd helper on Linux and macOS."
weight = 65
+++

Hypercolor lights ROLI Lightpads and LUMI Keys on Linux and macOS. It does this through [blocksd](https://github.com/hyperb1iss/blocksd), a separate free helper that keeps the Blocks awake and passes colors to them.

| Device | What Hypercolor sees |
|---|---|
| Lightpad, Lightpad M | A 15×15 grid of lights called **Grid** |
| LUMI Keys, firmware 1.3.0 or newer | A row of 24 key lights called **Keys** |

Hypercolor does not light other Blocks.

## Connect

1. [Install blocksd](https://github.com/hyperb1iss/blocksd#-install) and start it. `blocksd status` should list your Blocks.
2. On macOS, tell Hypercolor where to find it, then restart Hypercolor:

   ```bash
   hypercolor config set discovery.blocks_socket_path "/tmp/blocksd-$(id -u)/blocksd.sock"
   ```

3. Your Blocks appear on the **Devices** page. [Add them to a zone](@/studio/device-assignment.md) to light them.

You can start blocksd and Hypercolor in either order, and plug Blocks in at any time.

LUMI Keys are laid out as a straight row, so the canvas does not show the black keys higher than the white ones.

## React to touch

Touches on a Lightpad and presses of its button reach effects that listen for them. Try **Touch Ripple**, which glows under your finger and sends a ripple across the rest of your lights. Pressing harder makes it brighter.

## Troubleshooting

**No Blocks appear.** Run `blocksd status`. If it lists your Blocks, Hypercolor is looking in the wrong place. By default it uses `$XDG_RUNTIME_DIR/blocksd/blocksd.sock`, or `/tmp/blocksd/blocksd.sock` when that variable is not set. Set `discovery.blocks_socket_path` to the path blocksd uses and restart Hypercolor. Also check that `discovery.blocks_scan` is `true`, which is the default.

**The Lightpad works but LUMI Keys do not appear.** Update blocksd first. Older versions do not offer key lighting.

**The Blocks show their own animation for a moment.** blocksd loads a small program onto each Block before the first colors appear.
