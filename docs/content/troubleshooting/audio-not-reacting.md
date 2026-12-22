+++
title = "Audio not reacting"
description = "Your lights ignore the music. Read one level meter to find out why, then fix the source, the zone, or the effect."
weight = 20
+++

Hypercolor listens to whatever your computer is playing and hands the levels to effects that ask for them. When the lights ignore the music, one meter tells you which half of that chain is broken.

## Read the meter

1. Apply an effect that reacts to sound, such as **Iris** or **Audio Pulse**, so that Hypercolor has a reason to listen.
2. Play some music.
3. Open **Settings > Audio** and read the line under **Audio source**.

| The meter says | What is wrong | Fix |
|---|---|---|
| **Signal detected** | Capture works. The problem is the effect or its zone. | [The meter moves but the lights do not](#the-meter-moves-but-the-lights-do-not) |
| **Quiet. Play music to check the levels.** | Hypercolor is listening to a source that has no sound in it. | [The meter stays quiet](#the-meter-stays-quiet) |
| **Idle.** | Nothing is asking for sound, so Hypercolor isn't listening. | Apply an audio effect in a zone that is on, then look again. |
| **Audio capture is off.** | The switch is off. | Turn on **Audio capture**. |
| **Choose an audio device to receive a signal.** | The source is set to **Disabled**. | Set **Audio source** to **System Monitor**. |
| **Playback unavailable.** | There is no playback device Hypercolor can listen to. | [Playback is unavailable](#playback-is-unavailable) |
| **Audio access denied.** | The operating system refused. | [macOS: allow recording](#macos) |
| **Device unavailable.** or **Signal stopped.** | The chosen source was unplugged or went silent. | Reconnect it, or choose another source. |

Without a browser, `hypercolor diagnose --check input` reports the same problems, and the strip along the bottom of `hypercolor tui` shows the live spectrum.

## The meter moves but the lights do not

Sound is reaching Hypercolor, so look at what is drawing the lights.

- **The effect may not use sound.** Many do not. Audio Pulse is an easy test because the music drives it:

  ```bash
  hypercolor effects activate audio-pulse
  ```

- **The zone may be told to ignore it.** Each zone can opt out of the rig's audio, and that choice survives changing scenes. In **Studio**, open the **Zone options** menu on the zone's tab and turn on **React to audio**.
- **The signal may be too weak.** Hypercolor measures the real level, so music playing at very low volume gives a very small reaction. Turn the system volume up, or open **Advanced** in the Audio settings and lower **Quiet cutoff**. Anything quieter than the cutoff counts as silence.

If beats are missed, or flash when they should not, see the [tuning advice in Audio setup](@/guide/audio-setup.md#troubleshooting).

## The meter stays quiet

Hypercolor is listening to the wrong place. Set **Audio source** to **System Monitor**, which follows your default playback device.

If it is already on System Monitor, your music is probably playing through a device that is not the default. Either make that device the default in your system's sound settings, or choose it by name in **Audio source**. On Linux the names to look for end in `.monitor`: each one is a copy of what an output is playing.

```bash
hypercolor audio devices
```

The active source is marked with a star.

## Lights follow the room, not the music

They pulse when you talk or type, because **Audio source** is a microphone. Choose **System Monitor**.

System Monitor never falls back to a microphone. If there is no playback device to listen to, it stays silent and the meter says so. To react to sound in the room on purpose, choose **Default Microphone** or a named input.

## Playback is unavailable

### Linux

Hypercolor listens through PulseAudio, or through PipeWire's PulseAudio service. Check that one of them answers:

```bash
pactl list short sources
```

You should see at least one name ending in `.monitor`. If the command cannot connect, start the service:

```bash
systemctl --user start pipewire-pulse
```

A system with bare ALSA and neither service has nothing to listen to. Install PipeWire with its PulseAudio service (`pipewire-pulse` on most distributions).

If `pactl` works in your terminal but Hypercolor still finds nothing, the daemon may be running outside your login session. See [The daemon cannot reach your desktop session](@/troubleshooting/common-issues.md#the-daemon-cannot-reach-your-desktop-session-linux).

### Windows

System Monitor captures the default playback device. If the meter reports no playback, check that Windows has an enabled output device and that it is the default in **Settings > System > Sound**.

### macOS

Allow Hypercolor in **System Settings > Privacy & Security > Screen & System Audio Recording**, then restart the app.

A USB interface or headset that carries playback and a microphone on one device is left idle, so that Hypercolor never records the microphone by accident. Route playback through a virtual input instead: see [macOS playback and virtual inputs](@/guide/audio-setup.md#macos-playback-and-virtual-inputs).

## Still silent

Apply an audio effect and search [the log](@/troubleshooting/_index.md#read-the-log) for `Audio`. A working capture prints `Audio capture stream configured` with the source it opened, its sample rate, and its channel count. If that line is missing, the warning in its place names the reason.

Every key in the `[audio]` section of the config file is described in [Audio setup](@/guide/audio-setup.md#all-audio-config-keys). To build an effect that listens, see the [audio effects reference](@/effects/audio.md).
