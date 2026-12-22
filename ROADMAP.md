# Hypercolor roadmap

The [changelog](CHANGELOG.md) covers published releases. The [compatibility matrix](docs/content/hardware/compatibility.md) lists devices by driver and shows which models people have tested on hardware. This page covers what comes between them: what is being worked on now, and where help from a real rig makes the difference.

## On main since the last release

**Video on your lights.** Video layers play through the decoder your system already has: Media Foundation on Windows, AVFoundation on macOS and ffmpeg on Linux. Long animations stream instead of loading whole.

**A steadier picture.** Previews and lights hold their pace when a GPU readback or an LED sample arrives late, and screen previews arrive at the size and rate the viewer asked for.

**Less work per frame.** The compositor batches its GPU submissions, reuses frame storage and skips redrawing layers that did not change.

## In progress

**Zones an agent can manage.** Preview a look for several zones, save it without changing what is playing, put it on, and take only that look off again. The Hue driver gains per-lamp updates beside its streaming mode.

**Screen capture without the copies.** On Linux, compatible Wayland and Vulkan setups can hand the captured screen straight to the GPU, so a small preview of a 4K display stops costing a 4K copy.

**One model for screens and layers.** A screen's face is already a layer of the zone that places it. Next is making every device in Studio work that way, so face settings are where you expect and any device can take an extra layer.

## Where real rigs help

| Question                              | What to send                                                                                                                                 |
| ------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- |
| Does a beat arrive late?              | The effect, OS, playback device, track timestamp and whether the preview and lights move together.                                           |
| Does memory grow over a long session? | The active effects, open previews, elapsed time and memory use at the start and end.                                                         |
| Does a keyboard map correctly?        | A model and USB ID, connection mode, OpenRGB version and which physical keys differ from the preview. The wired Logitech G515 is a priority. |
| Does an unconfirmed device work?      | The exact model, firmware, OS, colors, zones and what happens after reconnecting.                                                            |

Share a [device report or bug](https://github.com/hyperb1iss/hypercolor/issues) or join [Discussions](https://github.com/hyperb1iss/hypercolor/discussions). Remove personal information before attaching logs.

## Longer term

We want to isolate crashes in HTML effects, make community effects easier to install and let different zones listen to separate audio sources. Each needs its own proof. A crashed effect should leave other zones running. Installing an effect should make its permissions clear. Switching audio sources should leave the other zones in time.
