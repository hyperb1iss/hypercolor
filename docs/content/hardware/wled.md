+++
title = "WLED"
description = "Connect WLED controllers: found over mDNS or by address, no pairing. Covers frame rate, controllers with several outputs, RGBW strips, DDP and E1.31 streaming, and every setting."
weight = 70
+++

WLED controllers (ESP8266 and ESP32) are found automatically and need no pairing. Hypercolor reads the LED count, the outputs, and whether the strip is RGBW from the controller, then streams a color for every LED.

## Prerequisites

- The controller and the machine running Hypercolor are on the same local network. If they are not, use [known addresses](#known-addresses).
- In the WLED web interface, under **Config > Sync Interfaces**, **Receive UDP realtime** is on and **Use main segment only** is off. Both are WLED's defaults.

## Find the controller

```bash
hypercolor devices discover --target wled
hypercolor devices list
```

The scan runs in the background. If the controller is not in the list yet, wait a few seconds and run the second command again.

Hypercolor listens for WLED's mDNS announcement (`_wled._tcp.local.`), then asks the controller itself for its name, LED count, and outputs over HTTP. If the announcement arrives but the controller does not answer over HTTP, it is listed and not connected; the next scan tries again.

A new controller waits at `known` until you add it to a [zone in Studio](@/studio/device-assignment.md). Hypercolor recognizes it by its MAC address, so a new IP address does not make it a new device.

### Known addresses

If mDNS does not reach the controller (another VLAN, a Docker bridge network, a filtering access point), list its address. Hypercolor contacts it directly on every scan:

```bash
hypercolor config set drivers.wled.known_ips '["192.168.1.42"]'
```

## Settings

| Key under `[drivers.wled]` | Default | What it does |
|---|---|---|
| `known_ips` | `[]` | Controller addresses to contact directly on every scan |
| `default_protocol` | `"ddp"` | `"ddp"` or `"e131"`, for every WLED controller |
| `realtime_http_enabled` | `true` | Switch WLED's live mode on and off over HTTP when streaming starts and stops. Turn it off if something else manages that |
| `dedup_threshold` | `2` | Skip a frame when no channel changed by more than this, from 0 to 255. `0` sends every change |

[Change a driver setting](@/hardware/network-devices.md#change-a-driver-setting) shows both ways to set these.

## Frame rate

Hypercolor streams as fast as the LED data lines can carry, between 15 and 60 frames a second. On an ESP32 the longest output sets the pace: 88 LEDs per output runs at 60, a single run of 900 RGB LEDs at 36. An ESP8266 drives its outputs one after another and gets half of that. Splitting a long run over several outputs of an ESP32 raises the rate.

If motion looks jumpy although the rate is right, check the controller's Wi-Fi. In WLED, open **Config > WiFi Setup** and turn on **Disable WiFi sleep**. With sleep on, the controller dozes between packets and frames arrive in bunches. A weak signal does the same.

While nothing changes, Hypercolor repeats the last frame every 2 seconds so WLED stays in realtime mode.

## Multi-output controllers

A controller that drives several strips from separate data pins, such as a Gledopto, a QuinLED Dig-Quad, or any ESP32 board with more than one LED output, appears with one segment per output. Segments are named `Output 1`, `Output 2`, and so on, numbered the way WLED's **Config > LED Preferences** lists the outputs. Each one can be placed, moved, and assigned to a zone on its own, so two strips on either side of a fireplace become two strips on the canvas.

Hypercolor splits a controller only when its outputs cover the realtime stream exactly: from LED 0 to the reported LED count, with no gaps and no overlaps. A single-output controller, or one whose outputs leave a gap, appears as one `Main` segment covering every LED.

Hypercolor streams the whole strip starting at LED 0, so every output receives its pixels only when **Realtime LED offset** is 0 and **Use main segment only** is off in **Config > Sync Interfaces**.

If you add outputs to a controller you already placed as `Main`, the rig keeps that placement. To place the strips separately, remove `Main` first, then add the individual outputs. Each physical LED can have only one placement across all zones. If an older rig already has both, keep the individual outputs and remove the overlapping `Main` placement.

## RGBW strips

Hypercolor detects RGBW strips by itself. Over DDP it sends red, green, and blue, and WLED decides how to use the white LEDs, following the white settings under **Config > LED Preferences**. Over E1.31 it computes the white channel and sends all four values.

## Streaming protocols

**DDP** is the default and right for almost every setup. It has nothing to configure on either side.

**E1.31 (sACN)** is for networks where DMX tools already expect it. To use it, set `default_protocol` to `"e131"` and match these in WLED under **Config > Sync Interfaces**:

| WLED setting | Value |
|---|---|
| Type | E1.31 (sACN) |
| Start universe | The one Hypercolor assigned |
| DMX start address | 1 |
| DMX mode | Multi RGB, or Multi RGBW for RGBW strips |

{% <callout type="warning"> %}
Hypercolor assigns universes from 1 upward as controllers connect and does not reuse one until its WLED driver restarts, so a controller that reconnects gets a new start universe. When WLED's settings do not match, the daemon log says so and names the universe it expects. If you need fixed universes, add the controller as a [pixel controller](@/hardware/pixel-controllers.md) and turn the WLED driver off.
{% </callout> %}

| | DDP | E1.31 |
|---|---|---|
| Port | UDP 4048 | UDP 5568 |
| Pixels per packet | 480 | 170 RGB or 127 RGBW |
| Priority | none | 150 |

Hypercolor also uses TCP port 80 on the controller to read its details and switch live mode.

## When Hypercolor disconnects

Hypercolor sends a black frame and switches live mode off, and WLED goes back to the preset or effect it was running. If the connection drops instead, WLED does the same by itself after its realtime **Timeout**, 2.5 seconds by default.

## Troubleshooting

**The controller is not found.** Check that it answers from the Hypercolor machine:

```bash
curl http://<wled-ip>/json/info
```

If that returns JSON, add the address to [`known_ips`](#known-addresses). If it does not, the problem is the network; see [Network device not discovered](@/troubleshooting/network-discovery.md).

**It is connected but the LEDs do not follow.** Confirm **Receive UDP realtime** is on in WLED and that no firewall between the two blocks UDP 4048 (or 5568 for E1.31). With E1.31, look for a "does not match Hypercolor output" warning in the daemon log.

**Only part of the strip lights.** Compare the LED count in `hypercolor devices controls "<controller>"` with **Config > LED Preferences** in WLED, and check **Use main segment only** and **Realtime LED offset**.

**Colors are wrong on an RGBW strip.** `hypercolor devices controls "<controller>"` should show **RGBW** as `true`. If it does not, choose an RGBW LED type under **Config > LED Preferences** and scan again.

**The strip flashes its own effect while Hypercolor runs.** WLED stopped receiving frames for longer than its timeout. Look for packet loss or a weak Wi-Fi signal, or raise **Timeout** in **Config > Sync Interfaces**.
