+++
title = "Nanoleaf"
description = "Set up Nanoleaf panels with Hypercolor: pair with the power button, stream to each panel, see the real panel arrangement in Studio, and react to touch."
weight = 60
+++

Hypercolor finds Nanoleaf controllers on your network, pairs with a press of the power
button, and gives every light panel its own color. Studio shows the panels in the
arrangement you built on the wall.

## Prerequisites

- The controller is set up in the Nanoleaf app and on the same local network as the machine
  running Hypercolor. If it lives on another VLAN, see
  [Fixed addresses](#fixed-addresses).
- Nothing else is streaming to the panels. A controller follows one streaming app at a time,
  so close the Nanoleaf desktop app's screen mirroring and similar features first.

## Find the controller

```bash
hypercolor devices discover --target nanoleaf
```

Or press **Scan** on the Devices page of the web UI. Hypercolor listens for the controller's
mDNS announcement (`_nanoleafapi._tcp.local.`) and also contacts every address in
`device_ips`.

## Pairing ⚡

1. Hold the **power button** on the controller for **5 to 7 seconds**, until its lights flash.
   It is now in pairing mode, which ends by itself after a short while, so go straight on.
2. Pair. On the Devices page of the web UI, click the controller's **Pair** button, then
   **Pair Device**. Or run:

   ```bash
   hypercolor devices pair "<device name or ID>"
   ```

3. Give Hypercolor a few seconds to read the panels. The controller then appears under
   **Unassigned** in Studio.
4. Add it to a [zone](@/studio/device-assignment.md). It connects, and the panels light up with
   whatever that zone is playing.

If you see "Hold the Nanoleaf power button for 5-7 seconds, then retry pairing", the
controller was not in pairing mode. Hold the button again and retry.

To unpair, choose **Forget** on the device's page in the web UI. You will need to pair again
before Hypercolor can use the panels.

## Panels and layout

Each light panel is a segment of the device, named `Panel <id>`, with one color. When you
place the device in Studio, the panels arrive together in their physical arrangement,
rotated the way you oriented them in the Nanoleaf app. Fitting and moving the group keeps its
proportions, and reconnecting does not reset where you put it. If you rearranged the
panels on the canvas and want the real arrangement back, use the device's **Hardware layout**
action in Studio. It can be undone.

Shapes hexagons, triangles, and mini triangles, the original Light Panels, Canvas squares,
Elements hexagons, and Skylight squares are drawn as their real shapes. Lines and the 4D
Lightstrip are strips. A panel type Hypercolor does not recognize still lights up; it just
has no outline. Controllers, connectors, power supplies, and the Rhythm module have no lights
and are left out.

{% <callout type="info"> %}
A device you placed before Hypercolor knew about panel outlines keeps its old outlines. Remove
it from its zone, assign it again, then use **Hardware layout**.
{% </callout> %}

### After you add or remove panels

Hypercolor reads the arrangement when it connects. Open the device on the Devices page and run
**Refresh Topology** under **Device options**, or:

```bash
hypercolor devices action <device-id> refresh_topology --yes
```

The device reconnects, so the panels pause for a moment.

## Touch input

On controllers with touch panels, touches reach your effects as input at the touched panel's
position, so effects such as Touch Ripple respond where you tap. The controller reports which
panel was touched and how firmly, not where on the panel. Hypercolor ignores Nanoleaf's own
gestures, such as double taps and swipes. If a controller refuses to send touches, the
lights keep working without them. If touches never arrive, a firewall on your machine may be
[blocking them](@/troubleshooting/network-discovery.md#allow-one-light-by-its-address).

Touch was built from
[Nanoleaf's Open API reference](https://nanoleaf.atlassian.net/wiki/spaces/nlapid/pages/2789310530),
which documents it for Canvas. Shapes firmware may behave differently.

## Settings

| Key under `[drivers.nanoleaf]` | Default | What it does |
|---|---|---|
| `device_ips` | `[]` | Controller addresses to contact directly on every scan |
| `transition_time` | `1` | How long panels fade between frames, in tenths of a second. `0` changes color instantly |

[Change a driver setting](@/hardware/network-devices.md#change-a-driver-setting) shows both ways to set these.

### Fixed addresses

```bash
hypercolor config set drivers.nanoleaf.device_ips '["192.168.1.70"]'
```

## Streaming details

| Purpose | Protocol | Port |
|---|---|---|
| Discovery | UDP multicast (mDNS) | 5353 |
| Pairing, panel layout, starting the stream | HTTP | 16021 |
| Colors (External Control v2) | UDP | 60222 |
| Touch | UDP, from the controller to your machine | assigned by the system |

Panels update up to **10 times per second**, and the default fade smooths the steps between
updates. Slow, flowing effects suit them better than fast strobes.

## When Hypercolor disconnects

The panels hold the last frame. Pick a scene in the Nanoleaf app to hand them back, or run
`hypercolor effects pause` before you stop Hypercolor to leave them dark.

## Troubleshooting

**The controller is not found.** Check that it responds in the Nanoleaf app from the same
network, then add its address under [Fixed addresses](#fixed-addresses).

**The panels are paired but show the wrong thing.** Another app is probably streaming to them.
Close it, then run **Refresh Topology** to reconnect.

See also [Network devices](@/hardware/network-devices.md) and
[Network device not discovered](@/troubleshooting/network-discovery.md).
