+++
title = "Philips Hue"
description = "Connect a Hue Bridge to Hypercolor: create an Entertainment area, press the link button to pair, and stream to your lights over the Entertainment API."
weight = 50
+++

Hypercolor drives Philips Hue lights through the bridge's **Entertainment API**, the same
low-latency path Hue Sync uses. Pairing gives Hypercolor its own key to your bridge, and
from then on colors stream straight to it over your local network. You do not need to sign
in to a Hue account.

## What you need

- A Hue Bridge that supports the Entertainment API (the square v2 bridge or newer) on the
  same local network as your machine.
- An **Entertainment area** in the Hue app. It tells the bridge which lights to stream to
  and where they sit in the room. Open the Hue app, find **Entertainment areas** in its
  settings, and create one with the lights you want to control. Without one, Hypercolor
  finds and pairs the bridge but has nothing to stream to, so it does not connect.
- Physical access to the bridge for pairing.

An area can stream to at most **20 channels**. Hypercolor refuses to stream to a larger one
instead of dropping some of its lights.

## Find the bridge

```bash
hypercolor devices discover --target hue
hypercolor devices list
```

Hypercolor listens for the bridge's mDNS announcement (`_hue._tcp.local.`). If that turns up
nothing and no bridge is already known, it asks Hue's lookup service at
`https://discovery.meethue.com`, which returns the local address of bridges on your internet
connection. If both are blocked, give Hypercolor the address yourself:

```bash
hypercolor config set drivers.hue.bridge_ips '["192.168.1.42"]'
```

## Pair with the link button

The bridge only hands out a key right after someone presses its button, so the order matters:

1. Press the **link button** on top of the bridge.
2. Within 30 seconds, pair. On the Devices page of the web UI, where the bridge reads
   **Needs pairing**, click **Pair**, then **Pair Bridge**. Or run:

   ```bash
   hypercolor devices pair "<bridge name or ID>"
   ```

If you see "Press the Hue bridge link button, then retry pairing", the button had not been
pressed or the 30 seconds had passed. Press it again and retry; nothing is stuck.

Hypercolor stores an application key and a client key, encrypted, under the bridge's ID, so a
new address from your router does not break the pairing.

## Bring the lights in

Pairing only stores the key. Two steps are left:

1. Scan again, so Hypercolor can read the lights in your Entertainment area:

   ```bash
   hypercolor devices discover --target hue
   ```

2. The bridge now appears under **Unassigned** in Studio. Add it to a
   [zone](@/studio/device-assignment.md). It connects, and the lights play whatever that zone is
   playing.

If the bridge is not in Studio after the scan, it has no Entertainment area yet. Create one in the
Hue app and scan again.

## Choose an Entertainment area

With several areas on one bridge, Hypercolor uses the first by name. To pick a specific one,
set its name or its UUID:

```bash
hypercolor config set drivers.hue.entertainment_config "Living Room"
```

Case does not matter. If nothing matches, Hypercolor falls back to the first area, so check
the spelling if the wrong lights respond. `hypercolor devices controls "<bridge>"` shows which
area is in use.

## Lights and layout

The bridge appears as one device, and each channel of the Entertainment area becomes a
segment of it, named after its lights where the bridge says so. A channel shows one color at a time. Place the
segments on the canvas like any other LEDs; see [Layouts](@/studio/layouts.md).

After you change the area in the Hue app, run a scan so Hypercolor picks up the new channels.

## Settings

| Key under `[drivers.hue]` | Default | What it does |
|---|---|---|
| `bridge_ips` | `[]` | Bridge addresses to contact directly on every scan |
| `use_cie_xy` | `true` | Send colors in the CIE xy space, matched to what each light can show. Turn it off to send plain RGB, which looks more vivid and less accurate |
| `entertainment_config` | not set | Name or UUID of the Entertainment area to use |

[Change a driver setting](@/hardware/network-devices.md#change-a-driver-setting) shows both ways to set these.

## Streaming details

| Purpose | Protocol | Port |
|---|---|---|
| Discovery | UDP multicast (mDNS) | 5353 |
| Pairing, area details, starting and stopping the stream | HTTPS, or HTTP if the bridge refuses HTTPS | 443, 80 |
| Color stream | DTLS over UDP | 2100 |

Hypercolor sends the bridge up to 50 frames per second and repeats the last frame every
second while nothing changes, so the bridge keeps the stream open. The bridge passes colors on
to the lights over Zigbee at its own, slower pace, so fast strobes soften on Hue bulbs.

With `use_cie_xy` on, each color is converted to CIE xy and brightness and pulled inside the
light's own gamut (Hue calls them A, B, and C). A light that does not report its gamut is
treated as C.

{% <callout type="info"> %}
Hue bridges use self-signed certificates, so Hypercolor does not check the bridge's
certificate. The color stream itself is authenticated and encrypted with the key you received
when pairing.
{% </callout> %}

## When Hypercolor disconnects

Hypercolor tells the bridge to stop streaming, and the bridge takes the lights back. Hue Sync
and other Entertainment apps can then use the area. Only one app can stream to an area at a
time.

## Troubleshooting

**The bridge is not found.** Check that your machine and the bridge share a subnet, or set
`bridge_ips`. The Hue app shows the bridge's address in its bridge settings.

**The bridge is paired but the lights do not follow.** Run
`hypercolor devices list`. If the bridge stays at `known`, go through
[Bring the lights in](#bring-the-lights-in). If it is `active`, check that the area in use
contains the lights you expect.

**Another app keeps taking the lights.** Quit Hue Sync or any other Entertainment app, then
disable and enable the bridge in Hypercolor to reconnect.

**Colors look flat.** Try `hypercolor config set drivers.hue.use_cie_xy false`.

See also [Network devices](@/hardware/network-devices.md) and
[Network device not discovered](@/troubleshooting/network-discovery.md).
