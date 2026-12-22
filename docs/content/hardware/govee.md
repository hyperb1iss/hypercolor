+++
title = "Govee"
description = "Drive Govee strips, bars, and bulbs over your local network: turn on LAN Control, find your lights, know which models show more than one color, and use a cloud API key for models without local control."
weight = 80
+++

Hypercolor talks to Govee lights over your local network with Govee's LAN protocol. No Govee account is involved for lights that support it. Models without local control can be reached through Govee's cloud instead, at a much slower pace.

{% <callout type="warning"> %}
Turn on **LAN Control** for each light in the Govee Home app first. It is off by default, it is set per light, and a light with it off never answers Hypercolor. This is the usual reason a Govee light does not show up.
{% </callout> %}

## Turn on LAN Control

In the Govee Home app, for each light:

1. Open the light and tap its settings icon.
2. Find **LAN Control** and turn it on.

If there is no LAN Control switch, first update the light's firmware in the app. If the switch still does not appear, that model has no local control. See [Models without LAN control](#models-without-lan-control).

## Find your lights

```bash
hypercolor devices discover --target govee
hypercolor devices list
```

A new light waits at `known` until you add it to a [zone in Studio](@/studio/device-assignment.md). Hypercolor turns the light on when it connects.

If the light and your machine are on different subnets, or your router filters multicast, list the light's address:

```bash
hypercolor config set drivers.govee.known_ips '["192.168.1.42", "192.168.1.43"]'
```

## What your light can show

Over the standard LAN protocol, a Govee light shows **one color at a time**. Hypercolor sends it the average color of the area it covers on the canvas, up to 10 times per second. That includes RGBIC strips and bars, whose segments cannot be set separately this way.

A few models also accept the faster stream Govee built for Razer Chroma, which carries a color for every LED at up to 25 frames per second. Hypercolor uses it automatically on the models it knows, currently **H619A** and **H70B1**. To check a light:

```bash
hypercolor devices controls "<light>"
```

**Razer Streaming** reads `true` on lights that get a color per LED.

## Settings

| Key under `[drivers.govee]` | Default | What it does |
|---|---|---|
| `known_ips` | `[]` | Light addresses to contact directly on every scan |
| `power_off_on_disconnect` | `false` | Turn the light off when Hypercolor disconnects |
| `lan_state_fps` | `10` | Most color updates per second for standard lights, 1 to 60 |
| `razer_fps` | `25` | Most frames per second for lights with Razer streaming, 1 to 60 |

[Change a driver setting](@/hardware/network-devices.md#change-a-driver-setting) shows both ways to set these. Govee lights are slow receivers, so raising the rates can make them lag instead of making them smoother.

## Ports

| Purpose | Protocol | Port |
|---|---|---|
| Scan, sent to `239.255.255.250` | UDP out | 4001 |
| Scan replies to your machine | UDP in | 4002 |
| Control, and direct scans of `known_ips` | UDP out | 4003 |

If another program holds port 4002, Hypercolor listens on a different port instead. Some lights always reply to 4002, so close the other program if lights go missing.

## When Hypercolor disconnects

The light holds its last color. Set `power_off_on_disconnect` to `true` if you would rather have it turn off.

## Models without LAN control

With a Govee developer API key, Hypercolor can reach the lights on your Govee account through Govee's cloud. Govee allows few requests, so a cloud light changes color about once every 6 seconds and stops when the day's 10,000 requests are used up. That suits slow washes of color. It does not suit anything that moves. Lights with LAN Control on keep using the local network even with a key stored.

**1. Get a key.** In the Govee Home app, go to **Profile**, then **Settings**, then **Apply for API Key**. Govee sends it by email.

**2. Give it to Hypercolor.** The key goes in through a Govee light Hypercolor has already found over LAN, and for now only through the API. Without at least one light that has LAN Control, there is no way to enter a key yet. Take the light's ID from `hypercolor devices list --json`:

```bash
read -rs GOVEE_KEY    # paste the key and press Enter; it is not shown
printf '{"values": {"api_key": "%s"}}' "$GOVEE_KEY" |
  curl -X POST http://localhost:9420/api/v1/devices/<device-id>/pair \
    -H 'Content-Type: application/json' -d @-
unset GOVEE_KEY
```

Hypercolor checks the key with Govee before it stores it, encrypted.

**3. Add the cloud lights to a zone.** Scan again, and they appear under **Unassigned** in Studio. Add each one to a [zone](@/studio/device-assignment.md) before you go on, because a light that is in no zone cannot connect.

```bash
hypercolor devices discover --target govee
```

**4. Connect them.** Cloud lights never connect by themselves, so run this for each one, and again whenever Hypercolor restarts:

```bash
hypercolor devices pair "<cloud light>"
```

The light is connected when the reply says **the device was activated**. If it only says that the key is already configured, the light is probably not in a zone yet. Go back to step 3, then run the command again.

To remove the key, open the light on the Devices page and choose **Forget pairing**.

## Troubleshooting

**A light is missing.** Check LAN Control first, then that the light and your machine share a subnet. If your router or access point filters multicast, list the light in `known_ips`.

**A strip shows one color instead of a pattern.** That is what Govee's LAN protocol allows on most models. See [What your light can show](#what-your-light-can-show).

**A cloud light stays dark, or went dark after a restart.** Connect it again with step 4 of [Models without LAN control](#models-without-lan-control).

**A cloud light has stopped changing.** The daily request limit is probably used up. Requests open up again 24 hours after the first one was counted.

See also [Network devices](@/hardware/network-devices.md) and [Network device not discovered](@/troubleshooting/network-discovery.md).
