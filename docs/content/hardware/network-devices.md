+++
title = "Network devices"
description = "Set up lights on your local network: what to switch on in each vendor's app, how discovery and pairing work, which ports to open, how to change driver settings, and what the lights do when Hypercolor disconnects."
weight = 40
+++

Philips Hue, Nanoleaf, WLED, Govee, LIFX, Twinkly, WiZ, Yeelight, and pixel controllers that speak sACN, Art-Net, or DDP all connect over your local network. Hypercolor finds them, streams to them, and stores any credentials on your own machine. Nothing on this page needs a cloud account, with one exception: some Govee models have no local control and can only be reached through Govee's cloud.

## Before you scan

Most lights only need to be on your Wi-Fi. A few want something switched on first, and this is the step people miss most often:

| Vendor | Do this first | Pairing in Hypercolor |
|---|---|---|
| [Philips Hue](@/hardware/hue.md) | Create an Entertainment area in the Hue app | Press the bridge's link button, then pair within 30 seconds |
| [Nanoleaf](@/hardware/nanoleaf.md) | Nothing | Hold the controller's power button for 5 to 7 seconds, then pair |
| [WLED](@/hardware/wled.md) | Nothing on a stock install | None |
| [Govee](@/hardware/govee.md) | Turn on **LAN Control** for each device in the Govee Home app | None for LAN devices; an [API key](@/hardware/govee.md#models-without-lan-control) for cloud-only models |
| [LIFX](@/hardware/lifx.md) | Nothing | None |
| [Twinkly](@/hardware/twinkly.md) | Close the Twinkly app while Hypercolor drives the lights | None |
| [WiZ](@/hardware/wiz.md) | Allow local communication in the WiZ app | None, or a signing key if your home uses "Only verified controls" |
| [Yeelight](@/hardware/yeelight.md) | Turn on **LAN Control** for each light in the Yeelight app | None |
| [Pixel controllers](@/hardware/pixel-controllers.md) | Set the controller's input protocol, then describe it in the config | None |

## Find your devices

The daemon scans when it starts and every five minutes after that (`discovery.scan_interval_secs`). To scan right now, press **Scan** on the Devices page of the web UI, or run:

```bash
hypercolor devices discover
hypercolor devices list
```

{{< img path="img/ui/ui-devices.webp" alt="The Devices page of the web UI, listing each device, with the Scan button in the header" />}}

`discover` starts the scan and returns immediately, so give it a few seconds before you list. A scan covers every enabled driver. To narrow it, name the drivers you want, and give slow networks more time:

```bash
hypercolor devices discover --target wled --target hue --timeout 20
```

`--target` takes a network driver's name, such as `hue` or `wled`. For wired hardware use `usb` or `smbus`, not the brand. If a name is not a target, the error lists the ones that are. `--timeout` is in seconds, defaults to 10, and tops out at 60.

### Add a new light to a zone

Finding a light does not start driving it. A new light shows up as `known` in `hypercolor devices list` and waits under **Unassigned** in Studio. Hypercolor connects to it once you [add it to a zone](@/studio/device-assignment.md), and reconnects by itself from then on. Hue and Nanoleaf appear in Studio only after you [pair them](#pairing-and-credentials).

| Status | Meaning |
|---|---|
| `known` | Found, not connected: not in a zone yet, or still needs pairing |
| `connected` | The connection is open and waiting for its first frame |
| `active` | Frames are flowing |
| `reconnecting` | The connection was lost and Hypercolor is trying again |
| `disabled` | You turned the device off |

### From the API

```bash
curl -s -X POST http://localhost:9420/api/v1/devices/discover \
  -H 'Content-Type: application/json' \
  -d '{"targets": ["wled"], "timeout_ms": 15000, "wait": true}'
```

Every field is optional. With `wait` left out, the call answers right away with a `scan_id`. With `wait: true` it answers when the scan finishes and reports what each driver found and what it might have missed. Only one scan runs at a time, so a second request during a scan gets **409 Conflict**.

## How each vendor is found

| Vendor | Method | Setting for fixed addresses |
|---|---|---|
| Philips Hue | mDNS `_hue._tcp.local.`, then Hue's `discovery.meethue.com` lookup if nothing else turned up a bridge | `bridge_ips` |
| Nanoleaf | mDNS `_nanoleafapi._tcp.local.` | `device_ips` |
| WLED | mDNS `_wled._tcp.local.` | `known_ips` |
| Govee | Multicast to `239.255.255.250:4001` | `known_ips` |
| LIFX | Broadcast to port 56700 | `device_ips` |
| Twinkly | Broadcast to port 5555 | `device_ips` |
| WiZ | Broadcast to port 38899 | `device_ips` |
| Yeelight | Multicast to `239.255.255.250:1982` | `device_ips` |
| Pixel controllers | None; they come from your config | `devices` |

mDNS is the protocol behind names like `wled-desk.local`: a device announces its service on the local network and Hypercolor listens. Like broadcast and multicast, it stays inside one network segment. If your lights sit on another VLAN or subnet, or something on the way filters multicast, list their addresses with the setting in the last column. Hypercolor contacts those addresses directly on every scan. [Network device not discovered](@/troubleshooting/network-discovery.md) walks through telling these cases apart.

Hypercolor recognizes a device by something that stays with the hardware (a MAC address, a serial, or a bridge ID), so a new address from your router does not rename it or lose its place in your layout. Reserving addresses in your router is still worthwhile for anything you list by hand.

## Change a driver setting

Each vendor page lists its settings. Set one from the command line and it takes effect right away: the daemon saves it, restarts that one driver, and scans for its devices again.

```bash
hypercolor config set drivers.wled.known_ips '["192.168.1.42", "192.168.1.43"]'
```

You can also edit `hypercolor.toml` yourself (`hypercolor config path` prints where it lives). The daemon reads that file only when it starts, so restart it afterwards:

```toml
[drivers.wled]
known_ips = ["192.168.1.42", "192.168.1.43"]
```

```bash
hypercolor service restart
```

With the desktop app, quit it from its tray menu and open it again instead.

To see a driver's current settings, run `hypercolor drivers controls wled`. The web UI has a switch for each driver under **Settings > Finding devices**, in **What to look for**; the other driver settings are not in the web UI. Turning a driver off disconnects its lights, and `hypercolor config set drivers.wled.enabled false` does the same.

## See what a device reports

```bash
hypercolor devices controls "Desk Strip"
```

This prints what the driver knows about one device: its address, model, firmware, LED count, frame rate, and details such as whether a Yeelight light is in music mode. Include it when you report a problem. Actions a device offers, such as **Refresh Topology**, are also on the Devices page, under its **Device options**.

Not sure which light is which? `hypercolor devices identify "Desk Strip"` flashes it for five seconds.

## Pairing and credentials

Hue and Nanoleaf need a button press on the device to prove you have it in front of you. In the web UI, an unpaired device reads **Needs pairing** on the Devices page; click **Pair** and follow the prompt. From the command line:

```bash
hypercolor devices pair "Living Room Bridge"
```

Pairing only stores the credentials. The lights follow once Hypercolor has read them from the device and you have added them to a zone. The [Hue](@/hardware/hue.md#pair-with-the-link-button) and [Nanoleaf](@/hardware/nanoleaf.md) pages have the exact steps.

Hypercolor encrypts the credentials on disk and reuses them after a restart, so you pair once. You need to pair again only if you factory-reset the device or remove Hypercolor from it.

To remove stored credentials, open the device on the Devices page and choose **Forget pairing**, or call the API with the device's ID:

```bash
curl -X DELETE http://localhost:9420/api/v1/devices/<device-id>/pair
```

## Ports and firewalls

"Out" is from the Hypercolor host to the device. A firewall that tracks connections lets the replies back in for direct traffic, but it usually drops replies to a multicast or broadcast search, because they come from an address the search was not sent to. If scans find nothing and the lights are on the same subnet, [A firewall on your machine](@/troubleshooting/network-discovery.md#a-firewall-on-your-machine) says what to allow for each vendor.

| Vendor | Out | In |
|---|---|---|
| Philips Hue | TCP 443 (or 80), UDP 2100, UDP 5353 | UDP 5353 |
| Nanoleaf | TCP 16021, UDP 60222, UDP 5353 | UDP 5353, and a changing UDP port for touch |
| WLED | TCP 80, UDP 4048 (or 5568 with E1.31), UDP 5353 | UDP 5353 |
| Govee | UDP 4001 and 4003 | UDP 4002 |
| LIFX | UDP 56700 | search replies to a changing UDP port |
| Twinkly | TCP 80, UDP 5555, UDP 7777 | search replies to a changing UDP port |
| WiZ | UDP 38899 | search replies to a changing UDP port |
| Yeelight | UDP 1982, TCP 55443 | search replies to a changing UDP port, and a changing TCP port for music mode |
| Pixel controllers | UDP 5568 (sACN), 6454 (Art-Net), or 4048 (DDP) | none |

Only two things reach the internet, both over HTTPS: the Hue bridge lookup at `discovery.meethue.com`, and Govee's developer API once you have stored a key.

## When Hypercolor lets go

Hypercolor disconnects from a device when you disable it, turn its driver off, or stop the daemon. What you see next depends on the vendor:

| Vendor | After disconnect |
|---|---|
| Philips Hue | The bridge takes the lights back |
| Nanoleaf | Panels hold the last frame |
| WLED | Goes dark, then returns to the preset or effect it was running |
| Govee | Holds the last color, or turns off with `power_off_on_disconnect` |
| LIFX | Stays on at the last color |
| Twinkly | Returns to the mode it was in before Hypercolor connected |
| WiZ | Holds the last color |
| Yeelight | Leaves music mode and holds the last color |
| Pixel controllers | Goes dark |

For lights that hold their last color, `hypercolor effects pause` turns the whole rig dark first. If the network drops or the machine loses power, Hypercolor cannot say goodbye, and each device falls back to its own timeout.

## One controller at a time

Give each light one thing to follow. When the vendor's app, a smart home integration, and Hypercolor all send colors to the same light, it flickers between them, and some devices (Twinkly, Nanoleaf, and Hue entertainment areas) accept only one streaming source. Close the vendor app and pause the light's automations while Hypercolor drives it.

## Lights without a driver here

If your lights are not listed, check the [compatibility matrix](@/hardware/compatibility.md). [OpenRGB](@/hardware/openrgb-fallback.md) can bridge some of the rest, and anything that accepts sACN, Art-Net, or DDP works through the [pixel controller driver](@/hardware/pixel-controllers.md).
