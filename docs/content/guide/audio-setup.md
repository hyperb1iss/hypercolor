+++
title = "Audio setup"
description = "Make your lights react to music: pick the right monitor or loopback source on Linux, Windows, and macOS, and verify with the TUI spectrum strip."
weight = 120
+++

Choose **System Monitor** in Audio settings and play a track. Apply Iris, then watch its pupil close on each kick. To react to sound in the room, choose **Default Microphone** instead.

## Auto-detection

The default setting (`device = "default"`) listens to playback when an effect needs audio. If the output is unavailable, the lights receive silence. Run `hypercolor diagnose --check input` to check for `audio_loopback_unavailable`.

**Upgrading from 0.10**? System Monitor no longer opens your microphone when it cannot find playback. If your lights used to follow room sound, select the microphone explicitly. Saved device names still work.

## Linux: finding the right source name

If auto-detection picks the wrong device (for example, you have multiple sound cards and the default sink is not the one your music plays through), you need to supply an explicit source name.

List all sources your system exposes:

```bash
pactl list short sources
```

The output looks roughly like this:

```
0  alsa_output.pci-0000_00_1f.3.analog-stereo.monitor  PipeWire  s16le 2ch 48000Hz  IDLE
1  alsa_input.pci-0000_00_1f.3.analog-stereo           PipeWire  s16le 2ch 48000Hz  SUSPENDED
2  alsa_output.usb-Focusrite_Scarlett_2i2.monitor       PipeWire  s16le 2ch 48000Hz  IDLE
```

Sources whose names end in `.monitor` are the loopback taps you want. Sources without `.monitor` are physical inputs (microphones, line-in). Use the full name of the monitor source that corresponds to your active output.

You can also ask the daemon what it already knows about:

```bash
hypercolor audio devices
```

This returns the sources the daemon has enumerated along with which one is currently active (marked with a star). The command works on every platform.

---

<a id="windows-enable-a-loopback-device"></a>

## Windows playback

System Monitor captures the default playback endpoint through WASAPI loopback. Leave it selected for speakers or headphones. If you already route audio through Stereo Mix or a virtual cable, you can pick that input by name.

<a id="macos-install-a-loopback-driver"></a>

## macOS playback and virtual inputs

For an output-only device, System Monitor uses a Core Audio tap. Allow system audio recording when macOS asks. If you declined, check **System Settings > Privacy & Security > Screen & System Audio Recording**.

Some USB interfaces and headsets expose playback and microphone channels on the same device. Hypercolor leaves these devices idle to avoid recording the microphone. To use one, install a virtual input such as [BlackHole](https://existential.audio/blackhole/), create a multi-output device with it and your speakers in Audio MIDI Setup, then select **BlackHole 2ch** in Hypercolor. Named inputs can require Microphone permission.

## Configuration

Audio settings live in the `[audio]` section of `hypercolor.toml`. On Linux that file is at `~/.config/hypercolor/hypercolor.toml`; see [Configuration](@/guide/configuration.md) for the Windows and macOS locations. A minimal explicit configuration looks like this:

```toml
[audio]
enabled = true
device  = "alsa_output.pci-0000_00_1f.3.analog-stereo.monitor"
```

Replace the device value with the exact source name you found above. If you want to restore auto-detection, set it back to `"default"`.

### All audio config keys

| Key | Default | What it does |
|---|---|---|
| `enabled` | `true` | Enable or disable the audio capture pipeline entirely. |
| `device` | `"default"` | Source name, `"default"` for the auto-detected monitor, or `"microphone"` for the default input. |
| `fft_size` | `1024` | Primary FFT window size. Larger = more bass resolution, more CPU. Valid: 256, 512, 1024, 2048, 4096. |
| `smoothing` | `0.8` | Temporal smoothing on the falling edge (0.0 = instant, 1.0 = frozen). |
| `noise_gate` | `0.02` | RMS level below which the pipeline emits silence. Raises to avoid flicker in quiet rooms. |
| `beat_sensitivity` | `1.2` | Beat onset threshold multiplier. Higher = fewer, stronger beats; below `1.0` fires on held bass notes. |

{% <callout type="info"> %}
Internally the `device` key maps onto an audio source type: `"default"` selects the system monitor, `"microphone"` selects the default input device, and any other string becomes `AudioSourceType::Named(...)`, resolved against the platform's device list at startup and on every live reconfiguration.
{% </callout> %}

---

## Applying an audio-reactive effect

Once the config is saved, restart the daemon (or let it hot-reload the config; `watch_config = true` is the default) and apply the built-in audio-pulse effect:

```bash
hypercolor effects activate audio-pulse
```

Music playing anywhere on your system should now drive your lights. To browse more audio-reactive effects, open the effects browser in the UI or TUI. If you want to author your own, the [@/effects/audio.md](@/effects/audio.md) reference documents the full `AudioData` surface effects receive each frame.

---

## Verifying with the TUI spectrum strip

The quickest way to confirm the audio pipeline is healthy is to open the TUI:

```bash
hypercolor tui
```

The bottom chrome of the TUI dashboard shows a real-time audio strip: a mini spectrum bar chart on the top row and a stats line below it with a level percentage, beat-confidence dots, and estimated BPM. If the bars are moving while music plays, the pipeline is alive.

{{< img path="img/tui/tui-dashboard.png" alt="TUI dashboard showing the spectrum strip at the bottom" />}}

If the strip shows "No audio", the daemon is not receiving samples. Work through the checklist below.

---

## Troubleshooting

**Spectrum strip shows "No audio" / lights do not react**

1. Run `hypercolor audio devices` and confirm the active device is a monitor or loopback source.
2. On Linux, run `pactl list short sources` and check that the monitor source you configured actually exists. If you recently changed your audio hardware or switched PipeWire profiles, the source name may have changed.
3. Check the selected playback device. On macOS, try a named virtual input if the device also has a microphone.
4. Check that `enabled = true` in `[audio]`. After editing the file, restart the daemon (or rely on `watch_config = true`, the default, to hot-reload) so the change takes effect.
5. On Linux, make sure nothing is preventing the daemon from connecting to the PulseAudio compatibility socket. On some minimal installs, `pipewire-pulse` is not running; start it with `systemctl --user start pipewire-pulse`.

**Lights react to room noise or voice instead of music**

Your `device` is pointing at a microphone input rather than a monitor source. Set it explicitly to the monitor or loopback source name for your platform.

**Auto-detection picks the wrong card**

Explicitly set `device` to the monitor source for your preferred output. On Linux, run `pactl list short sources` to confirm the name; elsewhere use `hypercolor audio devices`.

**Beat-synced effects miss kicks or flash between them**

If they miss kicks, lower `beat_sensitivity` in `[audio]` (try `1.0`). If they pulse on held bass notes between kicks, raise it (try `1.5`) and expect to lose some kicks. Raising it thins out flashes on hats and other bright hits only slowly, because part of the detector fires on them at almost any threshold, so going much past `1.5` mostly costs kicks.

**Lights are flickering on silence / in a quiet room**

Raise `noise_gate` (try `0.05` or `0.08`). This tells the pipeline to treat very low RMS levels as silence rather than feeding noisy near-zero data to effects.

---

For deeper troubleshooting (daemon logs, audio pipeline diagnostics, PipeWire routing), see [@/troubleshooting/audio-not-reacting.md](@/troubleshooting/audio-not-reacting.md).
