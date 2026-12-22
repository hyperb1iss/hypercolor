+++
title = "My device isn't supported"
description = "What to do when Hypercolor has no driver for your device: check the list, use it through OpenRGB today, and ask for a driver."
weight = 95
+++

When your computer sees a device but Hypercolor does nothing with it, there may still be a way to light it today. Work through these steps in order.

## 1. Look it up

Find the device in the [compatibility matrix](@/hardware/compatibility.md):

| Status | What to do |
|---|---|
| **Supported** | A driver exists, so something else is wrong. Go to [Devices not found](@/troubleshooting/devices-not-found.md) |
| **In progress** | Someone is working on the driver. [Try OpenRGB](#3-try-openrgb) in the meantime |
| **Researched** | We know how to talk to it, but nobody has written the driver. [Try OpenRGB](#3-try-openrgb), then [offer to test](#4-ask-for-a-driver) |
| **Blocked** | A driver exists, but the device's own firmware will not accept lighting. OpenRGB may still work |
| **Known** or not listed | [Try OpenRGB](#3-try-openrgb), then [ask for a driver](#4-ask-for-a-driver) |

## 2. See what Hypercolor sees

```bash
hypercolor devices unclaimed
```

This lists USB devices that no enabled driver recognizes. The **Devices** page shows the same list under **Other USB devices**. In the terminal, look at **Claimable By**:

- **It names a driver.** Hypercolor has a driver, but it is turned off. If the matrix lists your device as **Blocked**, leave it off and [try OpenRGB](#3-try-openrgb), because the driver cannot light it yet. Otherwise turn it on, using the driver name shown, then scan:

  ```bash
  hypercolor config set drivers.corsair.enabled true
  hypercolor devices discover
  ```

- **It says `no native protocol`.** Hypercolor has no driver. Keep going.

If a USB device is missing from this list, the computer may not see it at all. [Devices not found](@/troubleshooting/devices-not-found.md#not-seen-at-all) covers that. Memory, graphics cards, and many motherboards are not USB devices, so they never appear here. For ASUS Aura hardware, [set up SMBus](@/hardware/smbus-i2c.md). For any other brand, keep going.

## 3. Try OpenRGB

[OpenRGB](https://openrgb.org) supports many devices Hypercolor does not. Hypercolor can run it in the background and send it colors, while its own drivers keep handling everything else. A device connected this way works in scenes, layouts, and effects like any other.

The [quick setup](@/hardware/openrgb-fallback.md#quick-setup) takes a few commands.

## 4. Ask for a driver

Do this even if OpenRGB works. A Hypercolor driver responds faster and does not need a second program.

On the **Devices** page, choose **Ask for support** beside the device under **Other USB devices**. It opens the form with the USB IDs, your system, and your Hypercolor version filled in. You can also open the [device support form](https://github.com/hyperb1iss/hypercolor/issues/new?template=device-support.yml) yourself, for example for a network device.

You do not need to know anything about USB or protocols. These details help most:

- **The exact product.** Put the brand and model in the title. USB names such as "USB Keyboard" do not say which product it is. If you are not sure, a product link works, or a photo of the label with the serial number covered.
- **What it lights up,** what you want to change, and what controls it today: an app, buttons, or keyboard shortcuts.
- **Whether you can test.** Drivers are often written by someone who does not own the device, so a person willing to try a build makes a big difference.

Read through any diagnostics file before you attach it, because issues are public.

If the device has no lights or screen, it does not need Hypercolor support.

An AI agent with the [`rig-setup` skill](@/agents/rig-setup.md) can look for an existing request and prepare the form for you. To write the driver yourself, start with [Adding a driver](@/contributing/adding-a-driver.md).
