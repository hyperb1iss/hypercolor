+++
title = "Network device not discovered"
description = "Find out why a network light does not show up: vendor app switches, firewalls, Wi-Fi client isolation, separate subnets, and how to give Hypercolor a fixed address instead."
weight = 30
+++

Work through these steps in order when a Hue bridge, Nanoleaf controller, WLED board, or any other network light does not appear in `hypercolor devices list`. Most cases come down to a switch in the vendor's app, a firewall, or a network that keeps the search from reaching the light.

Pixel controllers (sACN, Art-Net, DDP) are never searched for. If one is missing, check its entry in the config; see [Pixel controllers](@/hardware/pixel-controllers.md#troubleshooting).

## 1. Check the vendor app

Some lights ignore local control until you allow it:

- **Govee:** LAN Control must be on for each light in the Govee Home app. [Details](@/hardware/govee.md#turn-on-lan-control)
- **Yeelight:** LAN Control must be on for each light in the Yeelight app. [Details](@/hardware/yeelight.md#turn-on-lan-control-first)
- **WiZ:** local communication must be allowed in the WiZ app. [Details](@/hardware/wiz.md#prerequisites)

Every light also has to be set up in its own app once, so that it is on your Wi-Fi.

## 2. Check that the light is reachable

Find the light's address in its app or your router's device list, then ping it from the machine that runs Hypercolor:

```bash
ping -c 3 192.168.1.42
```

If the ping gets no answer, go to [Client isolation](#client-isolation) and [Separate subnets](#separate-subnets). A few lights never answer a ping, so also check that the address is right and that the vendor's app can reach the light over Wi-Fi with your phone's mobile data off.

## 3. Scan and read the result

```bash
hypercolor devices discover --timeout 20
hypercolor devices list
```

The scan runs in the background, so wait until the timeout has passed before you list. A light listed as `known` was found. Before Hypercolor connects to it, it has to be [added to a zone](@/hardware/network-devices.md#add-a-new-light-to-a-zone). Hue and Nanoleaf need [pairing](@/hardware/network-devices.md#pairing-and-credentials) before that.

If you get `Discovery target 'wled' is disabled by config (drivers.wled.enabled=false)`, the driver is turned off. Turn it on under **Settings > Connectivity > Device Discovery**, or run:

```bash
hypercolor config set drivers.wled.enabled true
```

For details on what the scan did, ask the API to wait for it:

```bash
curl -s -X POST http://localhost:9420/api/v1/devices/discover \
  -H 'Content-Type: application/json' \
  -d '{"targets": ["wled"], "timeout_ms": 15000, "wait": true}'
```

The `scanners` list shows each driver's `status`, how many devices it found, and any `error`. `partial` means the scan may have missed something, and `gaps` says why: a search that could not be sent, a light that answered but could not be read, or more replies than one scan accepts. Hypercolor does not disconnect a light just because an incomplete scan missed it.

## 4. Rule out the cause

### A firewall on your machine

Searches go out by multicast or broadcast, and each light replies from its own address. Many Linux firewalls treat those replies as unrequested traffic and drop them, so the scan finds nothing although the light answered. What to do depends on the light.

**LIFX, Twinkly, WiZ, and Yeelight** reply to a port that changes with every scan, so there is no narrow rule to write. List their [addresses](#fixed-addresses) instead. Hypercolor then contacts each light directly, and the firewall lets the answer in. If one still does not appear, [allow that light by its address](#allow-one-light-by-its-address).

**Govee** lights reply to UDP port 4002. Open that port to your own network, replacing the range with yours:

```bash
# ufw
sudo ufw allow proto udp from 192.168.1.0/24 to any port 4002

# firewalld
sudo firewall-cmd --add-rich-rule='rule family="ipv4" source address="192.168.1.0/24" port port="4002" protocol="udp" accept'
```

This works while Hypercolor has port 4002 to itself. If another program holds it, Hypercolor listens on a port Linux picks, and the rule does not help.

**Philips Hue, Nanoleaf, and WLED** announce themselves over mDNS, on UDP port 5353. ufw lets that in unless you changed its defaults. With firewalld, turn it on:

```bash
sudo firewall-cmd --add-service=mdns
```

A ufw rule stays until you delete it. A firewalld rule is gone after a reload or a restart, so scan first, and if your lights appear, run the same command again with `--permanent` added.

To take the rules out again:

```bash
# ufw
sudo ufw delete allow proto udp from 192.168.1.0/24 to any port 4002

# firewalld
sudo firewall-cmd --remove-rich-rule='rule family="ipv4" source address="192.168.1.0/24" port port="4002" protocol="udp" accept'
sudo firewall-cmd --remove-service=mdns
```

With firewalld, a rule you also added with `--permanent` comes back at the next restart. Run its remove command a second time with `--permanent`.

The Windows installer adds rules for Hypercolor itself. If you use another firewall there, allow `hypercolor-daemon.exe`.

#### Allow one light by its address

Start with a [fixed address](#fixed-addresses), which is enough to find and control a light. Two features need more. Yeelight [music mode](@/hardware/yeelight.md#music-mode) and Nanoleaf [touch](@/hardware/nanoleaf.md#touch-input) have the light contact your machine, on a port Linux picks each time, normally between 32768 and 60999.

No narrow rule covers that. The one below opens the whole range to a single address, and so to every program on your machine that listens there. Use it to find out whether the firewall is the cause, then remove it. If you decide to keep it for one of those features, reserve the light's address in your router first. Otherwise the rule will one day apply to another device.

Music mode uses `tcp`, as shown. For touch, or for a search reply, write `udp` instead:

```bash
# ufw
sudo ufw allow proto tcp from 192.168.1.60 to any port 32768:60999

# firewalld, until the next restart
sudo firewall-cmd --add-rich-rule='rule family="ipv4" source address="192.168.1.60" port port="32768-60999" protocol="tcp" accept'
```

To remove it:

```bash
# ufw
sudo ufw delete allow proto tcp from 192.168.1.60 to any port 32768:60999

# firewalld; add --permanent and run it again if you made the rule permanent
sudo firewall-cmd --remove-rich-rule='rule family="ipv4" source address="192.168.1.60" port port="32768-60999" protocol="tcp" accept'
```

To see whether replies reach the machine at all, watch the port while you scan from another terminal. [Ports and firewalls](@/hardware/network-devices.md#ports-and-firewalls) lists the port for each vendor:

```bash
sudo tcpdump -n -i <interface> udp port 5353
```

Searches going out with no replies coming back point to the network or the light. Replies arriving while Hypercolor still finds nothing point to the firewall.

### Client isolation

Many access points can stop Wi-Fi devices from talking to each other. The setting is called client isolation, AP isolation, or wireless isolation, and guest networks usually have it on. Turn it off for the network your lights use, or move the lights to a network without it. If the machine running Hypercolor is on Wi-Fi as well, fixed addresses do not help, because the access point blocks direct traffic too.

### Separate subnets

Multicast and broadcast searches stop at the router. If your lights are on another subnet or VLAN, such as an IoT network, give Hypercolor their [addresses](#fixed-addresses) and let your router pass the [ports](@/hardware/network-devices.md#ports-and-firewalls) each vendor needs.

For Hue, Nanoleaf, and WLED you can instead forward mDNS between the networks. Avahi does it with `enable-reflector=yes`, and many routers have an mDNS or Bonjour option. That does not help Govee, LIFX, Twinkly, WiZ, or Yeelight, which use their own searches.

### Docker and virtual machines

A daemon inside a bridged container or a NAT virtual machine is on a separate subnet, so the same rules apply. Use host networking, or fixed addresses.

## Fixed addresses

Hypercolor contacts these addresses directly on every scan, without multicast or broadcast:

| Vendor | Setting |
|---|---|
| Philips Hue | `drivers.hue.bridge_ips` (the bridge only; it lists its own lights) |
| Nanoleaf | `drivers.nanoleaf.device_ips` |
| WLED | `drivers.wled.known_ips` |
| Govee | `drivers.govee.known_ips` |
| LIFX | `drivers.lifx.device_ips` |
| Twinkly | `drivers.twinkly.device_ips` |
| WiZ | `drivers.wiz.device_ips` |
| Yeelight | `drivers.yeelight.device_ips` |

```bash
hypercolor config set drivers.wled.known_ips '["192.168.10.50", "192.168.10.51"]'
```

The change applies right away and starts a scan. Each `config set` replaces the whole list. If you edit `hypercolor.toml` by hand instead, restart the daemon afterwards. Reserve the addresses in your router so they do not change.

With every address listed, you can also turn the searches off. `discovery.mdns_enabled` covers Hue, Nanoleaf, and WLED. LIFX, Twinkly, and WiZ have `broadcast_discovery`, and Yeelight has `multicast_discovery`:

```bash
hypercolor config set discovery.mdns_enabled false
```

## Still missing?

Run `hypercolor diagnose`, and include its output and the light's model when you [open an issue](https://github.com/hyperb1iss/hypercolor/issues). For USB and motherboard devices, see [Devices not found](@/troubleshooting/devices-not-found.md).
