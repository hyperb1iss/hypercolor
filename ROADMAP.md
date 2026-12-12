# Hypercolor roadmap

The [changelog](CHANGELOG.md) covers published releases. The [compatibility matrix](docs/content/hardware/compatibility.md) lists devices by driver and shows which models people have tested on hardware.

## Working toward 0.11

**One rig, independent zones.** Keep your desk on Iris while the theater plays a movie scene. Save the theater on its own, adjust its brightness or turn off audio reactions there. Taking that scene off reveals the look underneath.

**Music that stays in time.** Keep the beat steady as audio packet sizes change. Iris follows pitch and closes on kicks. Interlock moves two shutters against each other and cuts on offbeats. System Monitor listens to playback and stays silent when playback capture is unavailable.

**Studio and everyday controls.** Keep the Stage in view while editing layers. Show which zone a favorite will change, distinguish a paused effect from an empty zone and make failed settings changes visible.

**Rendering and devices.** Move HTML effects to Servo 0.9. Preserve key positions for sparse OpenRGB keyboards. Test the onboard logo on the ASUS ROG Strix B850-F Gaming WiFi7 NEO before extending support to other boards.

## Where real rigs help

| Question | What to send |
| --- | --- |
| Does a beat arrive late? | The effect, OS, playback device, track timestamp and whether the preview and lights move together. |
| Does memory grow over a long session? | The active effects, open previews, elapsed time and memory use at the start and end. |
| Does a keyboard map correctly? | A model and USB ID, connection mode, OpenRGB version and which physical keys differ from the preview. The wired Logitech G515 is a priority. |
| Does an unconfirmed device work? | The exact model, firmware, OS, colors, zones and what happens after reconnecting. |

Share a [device report or bug](https://github.com/hyperb1iss/hypercolor/issues) or join [Discussions](https://github.com/hyperb1iss/hypercolor/discussions). Remove personal information before attaching logs.

## Longer term

We want to isolate crashes in HTML effects, make community effects easier to install and let different zones listen to separate audio sources. Each needs its own proof. A crashed effect should leave other zones running. Installing an effect should make its permissions clear. Switching audio sources should leave the other zones in time.
