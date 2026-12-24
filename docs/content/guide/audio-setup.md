+++
title = "Audio setup"
description = "Make your lights react to music or to sound in the room, on Linux, Windows, and macOS, and tune how they respond."
weight = 120
+++

Many effects move with sound. Hypercolor listens to what your computer is playing, works out the volume, the beat, and the balance of low and high notes, and hands all of that to the effect.

To try it, play some music and apply an effect that listens:

```bash
hypercolor effects activate iris
```

On Linux and Windows this usually works with no setup. On macOS the system asks for permission first. Hypercolor listens only while something asks for sound, which is usually an effect but can also be [the terminal interface or another program](@/guide/input-capture.md#when-capture-runs). To stop it for certain, turn off **Audio capture** in Settings.

## Choose what to listen to

Open **Settings** in the web UI and find **Audio**. **Audio source** has these choices:

| Source | What it hears | Value in the config file |
|---|---|---|
| **System Monitor** (the default) | Whatever plays through your default speakers or headphones | `default` |
| **Default Microphone** | Sound in the room, through your system's default input | `microphone` |
| **Disabled** | Nothing. Audio effects get silence | `none` |
| A named device | One specific input, such as a line-in, a virtual cable, or the monitor of a particular output | The device's ID |

The line under the source is a live meter. It reads **Signal detected** when sound is arriving, **Idle** when Hypercolor isn't listening, and tells you what is wrong when there is a problem.

System Monitor never opens a microphone. When there is nothing it can listen to, it stays silent and keeps trying, so your room is never recorded by surprise. If you want your lights to follow a conversation or a stereo across the desk, pick a microphone yourself.

{% <callout type="info" title="The settings are locked?"> %}
Turning audio on or off and choosing the source are protected settings, because they decide when a microphone opens. You can change them in the desktop app, but not from an ordinary browser tab. See [Protected settings](@/guide/configuration.md#protected-settings) for how to change them without the app.
{% </callout> %}

List the sources your machine offers from a terminal. The one in use is marked with a star:

```bash
hypercolor audio devices
```

## Linux

Hypercolor listens through PulseAudio, or through PipeWire's PulseAudio service, which most current distributions run already. System Monitor follows your default output.

If your music plays through a different output, either make that output the default in your sound settings or choose it by name. Every output has a matching source whose name ends in `.monitor`:

```bash
pactl list short sources
```

```text
0  alsa_output.pci-0000_00_1f.3.analog-stereo.monitor  PipeWire  s16le 2ch 48000Hz  IDLE
1  alsa_input.pci-0000_00_1f.3.analog-stereo           PipeWire  s16le 2ch 48000Hz  SUSPENDED
2  alsa_output.usb-Example_Interface.monitor           PipeWire  s16le 2ch 48000Hz  IDLE
```

Sources without `.monitor` are microphones and line inputs. A system with plain ALSA and no PulseAudio service has no playback source for Hypercolor to find.

<a id="windows-enable-a-loopback-device"></a>

## Windows

System Monitor listens to the default playback device directly, so there is no driver or virtual cable to install. If you already route sound through Stereo Mix or a virtual cable, you can choose that input by name.

<a id="macos-install-a-loopback-driver"></a>

## macOS playback and virtual inputs

System Monitor uses the system's own audio recording. Allow it when macOS asks. If you said no, turn Hypercolor on under **System Settings > Privacy & Security > Screen & System Audio Recording** and restart the app.

Some USB interfaces and headsets put playback and a microphone on one device. Hypercolor leaves these alone, because it can't listen to the playback half without opening the microphone. To use one, install a virtual input such as [BlackHole](https://existential.audio/blackhole/), create a multi-output device in Audio MIDI Setup that contains both it and your speakers, and select **BlackHole 2ch** in Hypercolor. macOS may ask for Microphone permission for a named input.

## Keep one zone out of it

Each [zone](@/studio/zones.md) can ignore the rig's audio while the rest keep reacting. In **Studio**, open the menu on the zone's tab and turn off **React to audio**. The choice belongs to the zone, so it stays when you change scenes.

## Tune the reaction

Under **Advanced** in the Audio settings, or in the `[audio]` section of [`hypercolor.toml`](@/guide/configuration.md#audio):

```toml
[audio]
enabled          = true
device           = "default"
fft_size         = 1024
smoothing        = 0.8
noise_gate       = 0.02
beat_sensitivity = 1.2
```

### All audio config keys

| Key | Default | What it does |
|---|---|---|
| `enabled` | `true` | Turns audio capture on or off. |
| `device` | `"default"` | What to listen to: `"default"`, `"microphone"`, `"none"`, or a device ID from `hypercolor audio devices`. |
| `fft_size` | `1024` | How many samples each analysis looks at: 256, 512, 1024, 2048, or 4096. Larger values separate low notes better and react a little later. |
| `smoothing` | `0.8` | How slowly levels fall after a peak, from 0.0 (quickest) to 1.0 (slowest). |
| `noise_gate` | `0.02` | Anything quieter than this counts as silence. |
| `beat_sensitivity` | `1.2` | How strong a hit must be to count as a beat. Higher means fewer, stronger beats. |

A change made in Settings or with `hypercolor config set` applies right away. If you edit the file by hand, restart the daemon.

## Troubleshooting

**The effect misses kicks, or flashes between them.** To catch more kicks, lower `beat_sensitivity` (**Beat threshold** in Settings) to about `1.0`. If it pulses on held bass notes, raise it to about `1.5`. Going much higher mostly costs you kicks, because hats and other bright hits still get through.

**The lights flicker when nothing is playing.** Raise `noise_gate` to `0.05` or `0.08`.

**Nothing reacts at all.** [Audio not reacting](@/troubleshooting/audio-not-reacting.md) starts from the level meter and leads you to the cause.

**You upgraded from 0.10 and the lights stopped following the room.** Older versions fell back to the microphone when they couldn't find playback. Choose **Default Microphone** to get that back.

To build an effect that listens, see the [audio effects reference](@/effects/audio.md).
