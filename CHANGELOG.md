# Changelog

All notable changes to Hypercolor will be documented here.

This project follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)
and uses [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.13.2] - 2027-01-01

Web viewports can now show **pages on the home network** that the owner allows, and MCP agents can stage and inspect live effects without blanking a zone. The rest of the release fixes HTML effect rendering, network lights, large previews, and desktop app updates on Windows and macOS.

### Added

- ✨ Let a **web viewport** show an address on the home network, such as a Home Assistant dashboard, once the owner allows that exact host and port. Manage answers in the UI or through `/api/v1/web-viewport/home-addresses` (2a17692, #766)
- ✨ Stage **live effect previews** over MCP: `compose_scene` copies a zone's current layers and can save an editable scene with `mutation_mode: "live"` (d01a745, #782)
- ✨ Add MCP tools `capture_leds`, to read queued LED values, and `cleanup`, to delete an agent's own experiment. `cleanup` refuses scenes edited or renamed by someone else (d01a745, #782; 3356f5a, #784)
- ✨ Accept token-based `edits` in `install_effect`, up to 64 per call, and `name`, `adjust`, and `transform` in `add_layer` (d01a745, #782; 3356f5a, #784)

### Changed

- ♻️ Make Servo memory profiling opt-in through the `memory` argument of `diagnose`, because it can interrupt HTML rendering (d01a745, #782)
- ♻️ Leave rig members and layout out of MCP edit replies unless requested with `include` (d01a745, #782)
- ♻️ Lock settings that cannot be changed over Remote, and say to change them on the installation itself (419c42b, #770)
- ♻️ Use a template image for the macOS menu bar icon, so it matches the icons around it and dims while paused or disconnected (e7346d2, #783)

### Fixed

**Effects and audio**

- 🐛 Stop single-frame black flashes on raw WebGL effects, and let display faces capped at 30 fps reach that rate instead of about 22 (e60073b, #781)
- ⚡️ Keep HTML effects drawing while another page loads, instead of holding their last frame (80a3ae7, #787)
- 🐛 Restore the shape of `melBands`, which clamped to one flat level, and adjust the Spectrum face to match (e4997f0, #793)
- 🐛 Start an effect whose remembered preset was deleted, instead of answering `404` (0acc327, #778)

**Devices and layouts**

- 🐛 Reconnect network lights after output resumes, even when another network driver is disabled (e4997f0, #793)
- 🐛 Reject layouts that assign the same physical LEDs twice under different segment names or zones (b20aedc, #789)
- 🐛 Send Push 2 MIDI mode once per connection instead of every 5 seconds, which a USB capture linked to a freeze. If another MIDI client switches the Push to Live mode, reconnect it to return control to Hypercolor (fb7ccac, #773)
- 🐛 Show offline devices in Studio under their saved names (e4997f0, #793)

**Desktop and system**

- 🐛 Keep a good Windows update when the app is opened during installation, and roll back a release that exits right after starting (3028216, #777)
- 🐛 Let an updater reopen the macOS app once the new daemon answers, while the update is still being checked (657e0eb, #792)
- 🐛 Show one Dock icon on macOS, and reopen a closed window when it is clicked (e7346d2, #783)
- 🐛 Detect the screen lock on GNOME (72c2072, #775)
- 🐛 Name an unconfigured Mac after its host name instead of `hypercolor` (fe5cb59, #791)
- 🐛 Give the Windows launcher Hypercolor's icon and name, and open the app window clear of the taskbar (7e1c043, #786; e4997f0, #793)

**Web UI**

- 🐛 Finish sending a large preview picture before starting a newer one, so previews above the default canvas size no longer freeze (e4997f0, #793)
- 🐛 Keep menus and the color picker open while an unrelated pane scrolls, and hide **Install effect** where uploads are refused (0acc327, #778)
- 🐛 Clear the "Effect problem" banner once the layer plays again, and name the right layer (2a17692, #766)

### Security

- 🐛 Update `zbus` to 6.12.0 and 5.19.3 to fix a D-Bus denial of service (RUSTSEC-2026-0740) and a deadlock (RUSTSEC-2026-0752). This also resolves the previously ignored RUSTSEC-2026-0724 for `zbus` 5 (eef9ff2, #774; 4b48e70, #794)

### Breaking Changes

- **Raw WebGL effects keep their drawing buffer between frames**, whatever they pass for `preserveDrawingBuffer` (e60073b, #781)
  - Call `gl.clear` in pages that relied on the automatic clear. SDK effects need no change
- **`melBands` levels are lower** and now use the same scale as the spectrum bins (e4997f0, #793)
  - Retune custom effects whose thresholds or gains assumed the old values
- **`run_with_extensions` in `hypercolor-cli` takes the version to report** (e4997f0, #793)
  - Pass your product's version if you extend the CLI

### Metrics

- Total Commits: 24
- Files Changed: 295
- Insertions: +14,972
- Deletions: -2,632
<!-- -------------------------------------------------------------- -->

## [0.13.1] - 2026-12-28

A slow or unresponsive web page no longer freezes the lights or turns off every HTML effect. This release also adds `hypercolor skill`, which gives AI agents the guides that match the installed version.

### Added

- ✨ Add `hypercolor skill` to print the agent guides built into the CLI, with no daemon, network access, or valid connection profile needed (fd49db8, #768)
  - `skill list` names the guides
  - `skill get` prints a guide or one of its files, or writes the whole folder with `--output`
- ✨ Add `hypercolor skill install` to put a short `SKILL.md` for each guide in `~/.agents/skills`, and in Claude Code's skills folder if it is in use. Each file sends the agent to `skill get`, so the instructions follow Hypercolor updates (fd49db8, #768)
- ✨ Protect existing files in `skill install` and `skill get --output`: neither replaces differing files it did not write without `--force`, and neither writes through a link (fd49db8, #768)

### Changed

- ♻️ Load **web viewport** pages on a helper thread and keep the previous page visible until the new one is ready. Layers below stay visible until there is a first page to show (9cc7f50, #767)
- ♻️ Count web viewport refresh intervals from the end of the last load, and put off refreshing a page while a script keeps it busy (9cc7f50, #767)
- ♻️ Move the full agent guides to the `hypercolor-skills` crate, shared by the daemon and CLI. The top-level `skills/` folder, which `npx skills add` installs from, now holds short pointers to them (fd49db8, #768)
- 🔨 Pin the Nix flake to the 0.13.0 release artifacts (4fa1864, #765)

### Fixed

- 🐛 Fix a web viewport page that never answers freezing every light for ten seconds or more, then disabling all HTML effects until the daemon restarts. Pages still load one at a time, so other HTML effects can hold their last frame for up to 10 seconds (9cc7f50, #767)
- 🐛 Stop treating page errors as a dead Servo worker because of their wording. Only a lost worker now takes Servo down (9cc7f50, #767)
- 🐛 Fix closing one page deleting another page's framebuffer, which left that page unable to draw again (9cc7f50, #767)
- 🐛 Fix pages that never finish loading when they contain a blocked frame. The frame now gets an error page (9cc7f50, #767)

### Metrics

- Total Commits: 3
- Files Changed: 96
- Insertions: +7,977
- Deletions: -5,811
<!-- -------------------------------------------------------------- -->

## [0.13.0] - 2026-12-27

HTML effects now run **without network access** until you allow the sites they name, and no effect page can reach your home network. This release also adds an experimental driver for Gigabyte RGB Fusion 2 motherboards, turns LCD backlights off when screens go dark, and lets MCP agents on other computers connect with the control key.

### Added

- ✨ Ask before an effect uses the network. An effect names its sites in a `network-access` meta tag or the SDK's `network` option, and stays offline until you allow that list in the app or through `PUT /api/v1/effects/{id}/network-access`. It asks again if it names another site or starts reading keys, the screen or media (2c2ddd9, #747)
- ✨ Add an experimental `ite` driver for Gigabyte motherboards with an IT5702 or IT8297 controller, covering six onboard zones and two addressable headers. Only `D_LED1` on an IT5702 board had been confirmed when the driver was added, and boards with an IT5711 still need the OpenRGB fallback (f53b1d4, #757)
- ✨ Turn LCD backlights off when output is off on black, a screen's zone shows nothing, or its brightness is 0. This covers Corsair iCUE LINK, Nautilus and XD6 screens, Lian Li TL LCDs and Universal Screen, and Ableton Push 2. The Corsair Elite Capellix drops to its lowest level instead. The off commands are not yet confirmed on hardware (28c1eb6, #759)
- ✨ Let MCP agents on other computers connect directly with the control key once Hypercolor accepts network connections. Agents on the same computer, SSH tunnels included, still need no key (6163220, #748)
- ✨ Serve Hypercolor's agent skills over MCP, so agents that support MCP skills load them without an install. Each `SKILL.md` is also readable as a `skill://` resource (955637b, #742)

### Changed

- 🔄 Set brightness through the backlight on the supported LCD screens, so pictures keep their full range instead of being darkened (28c1eb6, #759)
- 🔄 Shorten the default MCP `list_effects` answer from about 165,000 to 13,000 characters for a page of 20 effects (955637b, #742)
- 👷 Move the web UI to Leptos 0.8.23 and drop the vendored `tachys` copy (820d0aa, #740)
- 👷 Credit outside contributors in the release notes using GitHub data (7d1cd51, #758)

### Fixed

- 🐛 Fix the Windows desktop app missing sleep and wake. Lights now turn off for sleep, and devices are set up again after waking (713fe55, #760, fixes #726)
- 🐛 Fix fans, coolers and rings not being offered on every open ARGB header, including ASUS motherboards, the Aura Terminal, the Corsair Lighting Node family and the NZXT Kraken Z3 (0c716a9, #761)
- 🐛 Fix a face saved with a screen staying lit after the screen's zone is switched off (b68680e, #762)
- 🐛 Fix the web app stopping when you leave Effects or Studio while presets are still loading (caedcc9, #756)
- 🐛 Fix effect controls named `location` navigating the page. Controls named `document`, `location`, `top` or `window` are no longer passed to effect pages (2c2ddd9, #747)

### Security

- 🔒 Block effect pages from reaching home network addresses or files outside their own folder, even when you have allowed them network access. Addresses are checked again as each connection opens, so a public hostname cannot point a page at your network (2c2ddd9, #747)
- 🔒 Isolate effects installed by agents from outside your network. They get their own folder and cannot ask for network access or read keys, the screen or media. Those agents can read console output only from such effects (2c2ddd9, #747)
- 🔒 Require the control key for MCP requests from other computers in every network mode, `lan_trusted` included, and for requests relayed by a local proxy (6163220, #748)
- 🔒 Update `zbus` to 6.9 to fix RUSTSEC-2026-0724, a D-Bus denial of service that could cut off the Linux session monitor. `tauri-plugin-single-instance` still uses `zbus` 5 on the user's own session bus (b55581b, #763)

### Breaking Changes

- **Effects that use the network stop connecting until they declare it** (2c2ddd9, #747)
  - Upgrade: add `<meta network-access="api.example.com" />` to the page, or set `network` in the SDK options, then allow the sites in the app. Only `https` and `wss` connections work
- **Web viewports refuse hostnames that resolve to a home network address** (2c2ddd9, #747)
  - Private IP addresses, `localhost` and `.local` names were already refused. Viewports now also refuse any other hostname that resolves to a home address, and the pages they load cannot make requests to home addresses
  - Upgrade: if a viewport reached a local device or service through such a hostname, replace it. Other viewport addresses need no migration
- **MCP `list_effects` no longer returns controls and presets by default** (955637b, #742)
  - Upgrade: pass `include` with `controls`, `presets` or both

### Metrics

- Total Commits: 13
- Files Changed: 392
- Insertions: +35,852
- Deletions: -27,411
<!-- -------------------------------------------------------------- -->

## [0.12.1] - 2026-12-24

A patch release focused on reliability fixes across the daemon, desktop app, TUI, web UI, and Linux packaging. It also closes a script-execution hole in effect cover serving, stops the CLI from sending API keys to the wrong hosts, and makes the TUI follow the selected theme on every screen.

### Added

- ✨ Let the desktop app window control a daemon started by the systemd user service. The app reads a credential file that the daemon writes at startup, readable only by the same user, and reads it again when the daemon restarts (1afae42, #739)
- ✨ Warn in the web UI when an effect is applied to paused lights, and show how to resume them with `hypercolor effects resume` (9921626, #734)
- ✨ Add a `--purge` flag to `scripts/uninstall.sh` for removing user data on purpose (0adb703, #729)
- 📝 Document how to light Home Assistant lamps together with Hypercolor zones using areas and role labels (681e18f, #724)

### Changed

- 🔄 Make every TUI view and widget use the selected theme instead of hard-coded SilkCircuit Neon colors. The theme background now fills the whole canvas, so light themes are readable. `hypercolor status` also follows the theme (b5e04ce, #725)
- 🔄 Update `opaline` to 0.5 so theme colors match the upstream palettes. The screen transition sweep now uses the active theme's panel color (0945760, #722)
- 🔄 Have MCP tools name each refused control value and give the reason, instead of returning a generic rejection (4943c62, #746)
- 🔄 Turn off Nagle's algorithm on API connections. Median WebSocket reply time over loopback drops from about 41 ms to 0.4 ms (ca2e2ad, #738)
- 🔄 Wake devices after sleep by disconnecting and reconnecting every USB and SMBus device, so controllers that lost power run their setup commands again (8f3bc76, #728)
- 👷 Make the release workflow wait out GitHub API 404s and retry signature downloads after transient 504s. These failures stopped the 0.12.0 release (70c622f, #730)

### Fixed

- 🐛 Fix the macOS app taking 10 seconds to quit while the app and daemon waited on each other (1b835b6, #721)
- 🐛 Fix HTML effects not drawing on deb, AUR, Nix and source installs. Service units now create and allow access to `~/.cache/hypercolor` (0adb703, #729)
- 🐛 Fix serial and SMBus lights not responding after an upgrade on Linux. The packaging hooks now replay the tty and i2c-dev udev rules too (0adb703, #729)
- 🐛 Fix Servo effects showing black frames after a page loads or wakes. The renderer now waits up to 100 ms for the page to paint (5e7912e, #744)
- 🐛 Fix HTML effects that fail to load showing as Active with a blank frame. The layer is now marked failed, the error is published, and the layers underneath stay visible (98c26e0, #736)
- 🐛 Fix the daemon failing to start when a device appears while saved lighting is being matched to devices, which happened often with ROLI Blocks (242aa6a, #737)
- 🐛 Fix the daemon and CLI crashing when nothing reads the log any more, for example after the terminal closes (cb8c648, #749)
- 🐛 Fix LIFX bulbs and Wooting v2+ keyboards applying gamma correction twice, which pushed dim colors toward black (4f078d2, #732)
- 🐛 Fix the audio **Smoothing** setting having no effect on the analyzer (9921626, #734)
- 🐛 Fix `hypercolor library presets apply <name>` failing because it sent the preset name to a route that only accepts IDs (36dd2c2, #733)
- 🐛 Fix OpenRGB setup hints downloading udev rules from a URL that returns 404. Hints now use OpenRGB's own flags, which also cover AppImage and Flatpak (36dd2c2, #733)
- 🐛 Fix macOS screen capture asking for permission on every frame. The answer is now cached for 1 second, and the capture-failure warning is logged once a minute (36dd2c2, #733)
- 🐛 Fix missed rescans when turning on USB drivers that share a backend. Also fix the hardware support status for the Lian Li wireless receiver and Dygma keyboards (ca2e2ad, #738)
- 🐛 Fix the web UI crashing when the Devices page closes during a scan. Toasts now outlive the page that created them (f0989eb, #727)
- 🐛 Fix backup downloads always failing in Chrome, and stop counting a closed file dialog as an error (aac23a8, #735)
- 🐛 Fix 8×2 matrices reopening as 4×4 in the attachment editor (aac23a8, #735)
- 🐛 Fix settings rows showing off switches for container drivers such as "USB devices" and "Motherboard" (aac23a8, #735)
- 🐛 Fix the daemon, CLI, TUI and app crashing at startup on systems with no CA certificates. The daemon now turns off web album art and logs a warning instead (37985c0, #731; 1afae42, #739)

### Security

- 🔒 Serve effect covers only after checking the file bytes: PNG, JPEG, WebP and GIF are accepted, SVG and documents are refused. Covers and uploads now send `nosniff` and `Content-Security-Policy: default-src 'none'; sandbox`. Before this, a cover could run scripts from the daemon's origin (8f0f9e4, #741)
- 🔒 Send a CLI profile's API key only to the host and port it was saved for. Before this, the key could reach any host the CLI was pointed at, including over plain HTTP. `localhost`, `127.0.0.1` and `[::1]` count as the same host (37985c0, #731)

### Breaking Changes

- **Routes with an optional body now require `Content-Type`** (37985c0, #731)
  - A request that has a body but no `Content-Type` now gets `415 Unsupported Media Type`. Before, the body was ignored, so clearing one zone cleared all zones and apply/activate ignored their targets
  - Upgrade: send `Content-Type: application/json` with every request that has a body
- **CLI API keys are tied to their saved host** (37985c0, #731)
  - Upgrade: if you use a profile key with another host, save a key for that host and port
- **`scripts/uninstall.sh` keeps user data by default** (0adb703, #729)
  - It now removes only installed folders. Scenes, layouts, effects and saved logins in `~/.local/share/hypercolor` stay
  - Upgrade: pass `--purge` to remove user data as well

### Metrics

- Total Commits: 26
- Files Changed: 157
- Insertions: +5,307
- Deletions: -1,298
<!-- -------------------------------------------------------------- -->

## [0.12.0] - 2026-12-23

Video layers now play in release builds through each platform's own decoder, and animated media decodes on worker threads. Agents and scripts can compose and undo multi-zone scenes, and the web UI has been redesigned to adapt to any window size. Many render, capture, and USB paths were also sped up.

### Added

- ✨ Play video layers through each platform's own decoder in the new `hypercolor-video-decode` crate: Media Foundation on Windows (loaded at run time), AVFoundation on macOS, and an `ffmpeg` subprocess on Linux. Previously no release build could play MP4 layers (#687)
- ✨ Add scene composition over REST, MCP, and the `hypercolor scenes compose` CLI command. It sets up, previews, saves, and removes lighting for several zones in one request without touching zones the request does not name (#685)
- ✨ Add MCP tools to inspect a zone, change its controls, save a snapshot, and take a scene off. Scene activation and undo can check the revision first and refuse conflicting edits (#685)
- ✨ Let the Hue driver update individual lamps alongside the Entertainment stream, each within its own color, white, and dimming range (#685)
- ✨ Add settings search and a dark/light/system theme to the web UI (#710)

### Changed

- 🔄 Redesign every web UI page to lay itself out by the available space, use plain-language labels, and keep actions visible instead of showing them only on hover. On a tablet, Studio keeps the canvas, devices, and layers on screen together (#710)
- 🔄 Decode animated media on a worker thread for each media producer instead of on the render thread. Uploaded animations record their frame count and duration, and stored assets are backfilled (#686)
- ⚡️ Reduce Wayland DMA-BUF capture on Vulkan: a 4K source feeding one 640x360 viewer now reads back 921,600 bytes instead of copying a 33 MB frame through the CPU (#698)
- ⚡️ Keep Windows Area capture reduction, scene-cut detection, and temporal smoothing on the GPU (#693)
- ⚡️ Batch GPU submissions, reuse frame storage across effects, previews, and device output, and cut redundant GPU sampling passes (#690, #694, #695, #707)
- ⚡️ Reuse buffers across native async USB transfers through `nusb` and keep commands ordered through their replies (#691)
- ⚡️ Rebuild the asset index by hashing objects 64 KiB at a time, so peak memory no longer grows with library size (#688)

### Fixed

- 🐛 Fix animations whose decoded RGBA size goes past 512 MiB or 16,384 frames (for example a 1080p GIF longer than 64 frames). They used to fail with "decoded animation exceeds safety limits" and retry the failed decode on every frame. They now stream from a 64 MiB window of frames ahead of the playhead. Shorter runs are still held whole, and a failed open stays failed until the asset changes (#686)
- 🐛 Fix USB, serial, and SMBus permission errors on systemd 258+ for users outside the `users` group by moving the rules from `99-hypercolor.rules` to `70-hypercolor.rules` (#716)
- 🐛 Fix lights going black when skipped frames dropped unfinished GPU LED readbacks (#701), and fix previews fading through unfilled textures after dropped frames (#696)
- 🐛 Present decoded media frames on the render clock so 60 Hz playback no longer repeats or skips frames, and hold file playback across pauses (#708)
- 🐛 Fix screen previews: deliver frames at the requested size and rate (#697), keep the preview cadence when a readback lands late (#692), rebind viewers when the capture source changes (#702), clear viewers when capture stops (#704), and keep pending previews through delayed cleanup (#715)
- 🐛 Stop Neon Clock and SilkCircuit HUD digits from overlapping, show each zone's color on effect cards, and fix small UI label and slider issues (#719)
- 🐛 Fix the Cargo target collector, which skipped every checkout with uncommitted edits and let build output grow unbounded (#689)

### Removed

- 🔥 Remove the GStreamer video path, which replaces it with the platform decoders above (#687)
- 🔥 Remove the idle dimming controls from the UI because nothing reports idleness. Their config keys still load (#710)

### Breaking Changes

- **Applying an effect or color to a named zone no longer wakes a paused rig.** Without a zone, it still wakes the rig (#685)
  - Home Assistant integration 0.11.1 works with this release and follows the same rule: after a pause, turn on the whole-rig light to resume
- **udev rules renamed to `70-hypercolor.rules`** (#716)
  - Install scripts replace the old `/etc` copy. Replug devices or reboot after upgrading
- **Video on Linux needs `ffmpeg`** (#687)
  - Install `ffmpeg` to play video layers. The AUR package lists it as an optional dependency

### Metrics

- Total Commits: 38
- Files Changed: 873
- Insertions: +74,208
- Deletions: -50,534
<!-- -------------------------------------------------------------- -->

## [0.11.0] - 2026-12-14

Zones now belong to the rig, so a scene can cover some zones and leave the rest alone, and several scenes can be on at once. Every surface follows: REST, MCP, CLI, TUI, tray and web UI can now act on a single zone. The release also adds keyboard-driven touch effects, reworks audio analysis, and signs installers and packages with ML-DSA-65.

### Added

- ✨ Give the rig its own **durable zones**. The scene manager now owns each zone's id, name, color, members and layout, and a scene covers some or all of them. Several scenes can be on at once, and each zone shows the highest one that covers it. Fades move only the zones that change hands (7c48343)
- ✨ Choose, save, rename, delete, and take off scenes zone by zone from the web UI scene picker and phone player. Locks follow the zone, and Studio undo still works after a scene switch (699f9fd)
- ✨ Address one zone by id or exact name from every remote verb. The MCP tools `set_effect`, `set_color`, `set_brightness`, and `set_output_power` take an optional `zone`. A new `hypercolor://zones` resource lists the zones. The CLI adds `--zone` and a `hypercolor zones list|show|on|off|set` command (ad6de2d)
- ✨ Control power and brightness per zone in the TUI, tray, sidebar, and Studio (612edc1, e02b00e)
- ✨ Let a zone opt out of rig audio. The choice survives scene changes and restores and is exposed in Studio and the typed API (80f14e2)
- ✨ Land host key presses as touch contacts on per-key RGB keyboards, placed with a new `key_layout` grid. Razer boards and the Corsair K70 Core RGB declare key matrices (df4485f, 1fe0833)
- ✨ Add input effects **Fracture**, **Interference**, **Overdrive**, **Stir**, **Echo Loop**, and **Interlock**, plus an SDK contact-sheet harness for input effects (de1082b, 65627c5, 5d8fb6b, 0dd6aff)
- ✨ Clock audio analysis by sample, separate pitch from attacks, and have the Iris effect follow stable pitches (64dd688, f98a82a)
- ✨ Serve conditional still images for live zones with a content `ETag`, so camera clients can read a zone without holding a WebSocket open (c14ff38)
- ✨ Split multi-output WLED controllers into one segment per output (71168b2)
- ✨ Drive the onboard logo on the ASUS B850-F WiFi7 NEO, place OpenRGB-bridged keys using the reported matrix, and listen before the handshake on Thermalright firmware 4.07 (ee69c66, d17eba2, 3a34124)

### Changed

- 🔄 On Linux, move the daemon from `SCHED_IDLE` or `SCHED_BATCH` to `SCHED_OTHER` at startup and apply the change to every existing thread. System status reports the class in an optional `cpu_scheduling` field (abf8254)
- 🔄 Activating the **Default** scene now takes saved scenes off (7c48343)
- 🔄 Prefer the hybrid `X25519MLKEM768` key exchange in native engine TLS clients, with a fallback to classical groups (890c59b)
- 🔄 Update Servo to 0.9 and pin the Rust toolchain to 1.99.1 to pick up the FFI bool miscompile fix (f6db863, f2e6462)
- 🔄 Wait for a scene to load, then fade every light into it (d82fc4a)

### Fixed

- 🐛 Fix zone brightness, zone listing, and zone names in scenes (8247464)
- 🐛 Fix screen capture so native pixels reach effects and previews, previews stay live when screen effects join, and macOS returns screen buffers after GPU completion (72f279a, 47937e1, 41f7f4d, 90c5215)
- 🐛 Fix audio capture so it listens to playback without falling back to a microphone, honors the default input, and keeps short attacks and offbeats through quiet windows (43f3717, 805a667, 532687c)
- 🐛 Fix Nollie 8 OS2_1 so it is driven over HID interface 2 and accepts fan templates on its channels (ac49128, 26a4cb0)
- 🐛 Cover the third Corsair K70 Core RGB id and pin every key to its LED (0250255)
- 🐛 Keep resized strips across rediscovery, recover attachment wiring when controller outputs change, and keep a live network device through one missed scan (8bc754f, 64a8bc2, 542f2de)
- 🐛 Stream multipart uploads into the media library (ad33358)
- 🐛 Read Servo pixels on Windows without a native window, and keep elevated support setup out of the user profile (007268d, 8ca53bb)

### Security

- 🔒 Authenticate installers and packages with **ML-DSA-65** signatures bound to tag, name, and digest. Historical artifact digests are frozen in `packaging/release-digests.tsv` so existing installs can cross the signing transition (83cc9ab, fe11092)
- 🔒 Bump `serde_json` to 1.0.157 for RUSTSEC-2026-0650 (stack overflow while parsing untrusted input) and RUSTSEC-2026-0649. Record RUSTSEC-2026-0620 for `curve25519-dalek` 4 under `webrtc-dtls` as not affecting the x-only path Hypercolor uses (598ee6e, e858e55)

### Breaking Changes

- **Storage migration**: the first start migrates `scenes.json` to schema 4 and `runtime-state.json` to schema 2 and keeps both originals as `*.pre-durable-zones.bak`. Release 0.10 refuses the new files (7c48343)
  - To downgrade, restore both `.bak` copies before starting 0.10
- **`PUT /scenes/{id}` no longer creates or edits zones**, and it refuses a live document that shows more than one scene (7c48343)
  - Manage zones through the zone endpoints. Scene create, snapshot, activate, and deactivate requests take zones by id or exact name
- **MCP and CLI zone names must match exactly** (case and surrounding whitespace ignored). A partial name is refused with a suggestion (ad6de2d)
  - The three older tools that accepted a unique partial name still accept one

### Metrics

- Total Commits: 103
- Files Changed: 1102
- Insertions: +91,205
- Deletions: -21,492
<!-- -------------------------------------------------------------- -->

## [0.10.0] - 2026-11-26

Add six new lighting drivers (LIFX, Twinkly, WiZ, Yeelight, Adalight, and a generic sACN/Art-Net/DDP pixel driver), native NZXT, Wooting, Thermalright, and more Razer and Corsair hardware, and transactional Windows and macOS installers with update services. Every REST collection route now answers with `ListResponse`, and drivers now share bounded I/O, a session table, and a single delivery-receipt contract.

### Added

- ✨ Add **LIFX** LAN driver with discovery, pacing, and emulator-backed tests (`hypercolor-driver-lifx`) (f1ddac8, 1a11244)
- ✨ Add **Twinkly** network driver that gives up its login when another app takes over and restores the device mode afterward (a2ebe0d, 88b0092, 581e711)
- ✨ Add **WiZ** and **Yeelight** network drivers with limits on discovery and reply sizes (4d71b47, b94bc57)
- ✨ Add **Adalight/AWA** serial LED driver that authorizes every port open against the live config (a495ba8, a77bff8)
- ✨ Add generic **sACN, Art-Net, and DDP pixel driver** on a new `hypercolor-pixel-protocols` crate that now holds the DDP and E1.31 encoders (20306321, 3a2b427)
- ✨ Add native **NZXT** Gen2 and Kraken Elite v2 lighting protocols, plus **Wooting** per-key RGB encoders behind scoped udev rules (7e4c3c0, b167dbd, 189f1b9)
- ✨ Add **Thermalright** HID LCD driver for `0416:5302` (#609) and the **Razer Chroma Addressable RGB Controller** (096dd38, e1e7312)
- ✨ Register Razer Tomahawk ATX, Raptor 27, Core X Chroma, and more Kraken headsets; register Corsair NXP/CUE peripherals on input-safe HID interfaces (0b139a2, 1ba5079, 218c01f)
- ✨ Label drivers and protocols as **stable or experimental**, show tiers in the CLI and UI, and record how each device was verified (aeb2e0a, c03595a, 592d973, 52cea86)
- ✨ Add **Windows release units**, an NSIS installer, a stable launcher, a recovery bootstrap, and an update service that the app quits for when asked (a7e6bb0, 2dbca96, a403449, 7b629e3)
- ✨ Add **macOS app bundle** releases that swap with `RENAME_SWAP` on APFS, keep launchd gated during the swap, and adopt a bundle dragged out of the DMG (c1de4fe, 86270fc, 7a11b81, 185cc87)
- ✨ Add an Artifact Signing script and a separate CI job that signs Windows binaries and the installer (2f26a25, 0b01e6a)
- ✨ Add **layer scope** so a layer can target some of a zone's outputs, and make a screen's face a layer of the zone that places it (#571, #572, #573)
- ✨ Add undo and redo for layer add, remove, and reorder in Studio, reset/type/step on every inspector slider (#596), and a docked composition panel (e2340ad, ba4e12f)
- ✨ Render CSS `backdrop-filter` in effects and faces, and give each screen a backdrop from its own zone (#568) (af32e58)
- ✨ Add Nanoleaf panel geometry and touch input streaming (a802304)
- ✨ Generate the REST reference docs from the OpenAPI document, with a CI check that fails when they drift (b8cf8b9, 626ea60)
- ✨ Read older backup schemas and refuse newer ones by name; publish the 1.x stability and versioning policy (0b313fd, db329fd)

### Changed

- ♻️ Move every network and serial driver onto shared **bounded HTTP and framing primitives** and a revocable **session table**, and add a `cargo deny` ban that keeps drivers off raw `reqwest` (86578de, 61bbdab, c62c0d4)
- ♻️ Build backends from a required `DriverContext`, make disconnect and retirement one contract, and return one exact receipt per submission (c8dfb97, 871c0b4, cc9ffa3)
- ♻️ Replace output cadence with a single output policy, and let a backend require identical sends before suppression (b09ddff, f0da24a)
- ♻️ Bound discovery admission and probing in one place, and separate observations from permission to infer that a device is gone (87141b9, 501463c)
- ♻️ Register built-in drivers from one table, and make default-disabled a descriptor fact (6d3f944, 63ebcbf)
- 🔄 Move to Servo 0.8.0 with `servo-script` vendored unmodified (c9fa6ed)
- 🔄 Withhold natively driven NZXT and Wooting devices from OpenRGB (99d62af, 14e3cc2)
- 🔄 Ship the Dygma driver disabled until the Defy can light (7ef4b42)
- 🔄 Rebuild the Studio output properties panel as a single bar and replace sidebar zone rows with a compact selector (13dc68e, 25bf945)

### Fixed

- 🐛 Send sRGB bytes to devices that apply their own gamma (#575)
- 🐛 Reach Razer Blade lighting through HID feature reports and drive the K95 Platinum light bar (a46dc87, 04087e7)
- 🐛 Stop the serial transport from parking runtime workers, and report a failed serial send as a disconnect (e7f5ca1, 620a64e)
- 🐛 Fix PawnIO broker pipe crashes and dropped requests on Windows 26H2 (#607)
- 🐛 Keep untouched LEDs lit when the LED shape changes, and keep an effect running when its layer is replaced (#597) (c042bcc)
- 🐛 Stop a composition from binding another zone's compose params (#595), and write member edits through to the layout a zone follows (#587)
- 🐛 Release Servo's extra reference to every script private and collect garbage after sustained script evaluation (d03b905, 26bd309)
- 🐛 Move WebView2 to the background when the window is hidden or minimized (#605)
- 🐛 Keep a failed Windows install from costing the user anything, and recover from a power loss or lost firewall rule (4b9b289, 6dc983c)

### Security

- 🔒 Scope udev grants to each product's lighting interface for Razer, ASUS Aura, QMK, Corsair, Wooting, Nollie, PrismRGB, and Lian Li, and stop granting Dygma HID and USB nodes (2ea7267, cf966c6, fcc8e02, 2751274, e03f999)
- 🔒 Bump `libz-sys` for a zlib overflow (#602) and patch the `url` and `cookie` advisories RUSTSEC-2026-0592 and 0594 (#606)
- 🔒 Keep the Nanoleaf auth token, the WiZ signing key, and HTTP URLs out of errors and logs (b38ba1d, 3e818a5, 2e87f19)
- 🔒 Verify the Windows update service before trusting its pipe, and hold vendor binaries to their exact signatures and bytes (9992055, 763c630)

### Removed

- 🔥 Remove the `RawKeyPrefix` alias for `HostScanCodePrefix` (dcc3eca)
- 🔥 Remove the unused legacy launcher claim check from the daemon (ae12f14)
- 🔥 Remove the WLED driver's own `ddp.rs` and `e131.rs` encoders, which now live in `hypercolor-pixel-protocols` (20306321)

### Breaking Changes

- **Every REST collection route now returns `ListResponse`** (721b9b1)
  - Clients must read items from `data.items` instead of a bare array
- **The Python client decodes the new collection shapes** (0552064)
  - `ControlSurfaceListResponse` becomes `ControlSurfaceDocumentListResponse` and `DisplaySummaryListItem` becomes `DisplaySummary`
- **The Python client merges enum union branches into one tolerant enum** for `ApplyImpact`, `ComponentCategory`, `ControlKind`, and `DriverTransportKind` (8ff1b42, 6d1194a)
  - The higher-numbered variant modules (`*_type_2` and up) are deleted. The `*_type_0` and `*_type_1` modules still exist
  - Imports of the deleted modules must switch to the merged enums. Enum values that a newer daemon adds are now kept instead of failing to decode
- **Scenes move to storage schema 3** to carry layer scope, and the runtime session gains a schema version (97ddca0)
  - 0.9.0 reads scene schema 2, so export a backup from 0.9.0 before upgrading for a path back
- **udev rules are narrower** (2e0fe72)
  - Linux users upgrading from 0.9.0 must reinstall `99-hypercolor.rules` so devices stay accessible

### Metrics

- Total Commits: 418
- Files Changed: 1,916
- Insertions: +229,978
- Deletions: -62,839
<!-- -------------------------------------------------------------- -->

## [0.9.0] - 2026-11-03

Portable setup backup and restore lands end to end: export a full configuration as a verified archive, preview it, and restore it through durable transactions with device remapping. The release also brings a phone-first UI pass, Lian Li wireless driver correctness work, and a move to Servo 0.7.0.

### Added

- Add **portable setup backup and restore**: streamed archive export, preview, and apply across scenes, layouts, media, templates, device bindings, and custom HTML effect bundles (`portable_setup`, `domain/portable_setup/`, d84a10d, cc3c8e8, 3081aeb)
- Add `/backups` REST endpoints for export, preview, and apply, with locked route inventory coverage and generated Python client models (38572f4, b8599fb, 948564c)
- Add **configuration-only transfer** so a backup can move settings without local resource files (b65d1ee)
- Add backup download and restore controls to the UI, gated on peer capabilities for remote installations (772396b, cb2f201)
- Add **write-behind admission** to the atomic writer, with durable-transaction waits, controlled-shutdown release, and flush timeout reporting that names the destination (5085c0d, 4748458, 5f601c5, feff7ec)
- Add a phone layout signal at the `md` boundary plus a bottom sheet component, docked now-playing strip, and player sheet (3ba1b52, 02c2b08, 293b5e6)
- Add phone-specific navigation and views: extension items behind a **More** tab, Effects split into Browse and Controls, Media details in a sheet, and a Studio zone summary in place of the editor (e8115b7, dc689f0, 1fafdb2, ec8944a)
- Add shared transactional storage for terminal and client preferences (4127e9f, `client_preferences`)

### Changed

- Move to **Servo 0.7.0** with `servo-script` vendored unmodified (00cd235)
- Bump the vendored `libsqlite3-sys` to 0.36.0 with SQLite 3.51.3 bundled (4f7fd21, 37cf258)
- Cancel and drain admitted API work before shutdown completes, bounding request dispatch future storage (a23843f, d75c72a, 4567afb)
- Reduce UI work: localize ambient hue updates to visual consumers, share scene reads with active effect controls, and drop unused telemetry and repeated effect definitions (686e696, c6478b9, e246cb2)
- Write the runtime session behind scene mutations instead of on the mutation path (2e871a0)
- Give small controls finger-sized hit targets on touch, show hover-only actions on touch, and gate custom hover styles on hover-capable pointers (b4baae1, a92f159, 9e6d515)
- Stop naming the daemon in user-facing errors and call the running Hypercolor an installation in user copy (8b7b918, cd01a23)
- Separate portable contracts from domain services and share profile validation between attachments and setup restore (5f2439c, 49e1b34, a7222da)

### Fixed

- Fix SQLite defects by bundling 3.51.3 in the vendored `libsqlite3-sys`: a close/open **mutex-ordering deadlock**, wrong results when an `EXISTS` subquery is converted to a join, and database corruption on WAL reset (37cf258; vendored unmodified in 4f7fd21)
- Release the extra reference held on every script private, and collect garbage after sustained script evaluation, so long-running HTML effects stop leaking (29083c0, 321479f)
- Fix Lian Li TL LCD wireless transport: flush the TX's statuses before a master query (9c97547), drain status packets once a second (172c88a), keep the vendor's air gap between RF frames (92f6fb4), order RGB batches to switch clusters less often (3cd83e0), keep RGB tags off valid receiver slots (3fda9d0), send fan speed only when a cluster drifts (d3071f3), resync stalled fans instead of resetting the TX (1f712a0), confirm a held fan duty on recovery (730ff2d), and keep the clock broadcast's address bytes at the sentinel (1c2cc5a)
- Recover portable restores before ordinary state writers run at startup, and restore the default scene independently of selection (80c8d75, f96a700, c41b286)
- Preserve captured scene geometry after restart and keep layout metadata when creating a primary zone (56e1e70, 81f78c0)
- Preserve valid scenes, authored device references, and unavailable default faces while display targets are offline (7e90dd7, 2d34480, 9a6563f)
- Close retirement readers and retired templates before atomic replacement (1673924, e632351)
- Fix UI listener and focus leaks: remove the modal keydown listener on unmount, stop the Devices page leaking its Escape listener, and keep Tab inside modals past roving tabindex groups (130bf64, 6803fd7, 84b12ec)
- Contain overscroll in every phone scroll owner, let nested lists chain to the page, and keep the phone Effects view in the URL as a complete tabs pattern (5b4e5ff, 77237cc, 9893a17, fdf20c4)
- Fix sheet flick decay across a pause and allow one frame of grace (8502b92, 4cec525)
- Scope flush attempt counts to the last landing and compile shutdown waits in Windows production builds (e8db80b, 7200262)
- Smooth Studio tab, panel, and drag interactions (e8cf9bb)

### Security

- Update `libz-sys` past the environment logging advisory (9e121a1)

### Removed

- Remove the vendored `utoipa-swagger-ui` tree in favor of the upstream 10.0.2 release (a61e9c6)

### Metrics

- Total Commits: 137
- Files Changed: 912
- Insertions: +643,692
- Deletions: -26,317
<!-- -------------------------------------------------------------- -->

## [0.8.1] - 2026-10-28

### Fixed

- Accept dimension-free layout responses in the Python client, restoring Home Assistant snapshot loading against the updated daemon API.
- Keep configured canvas resolution authoritative when loading saved layouts.
- Preserve fractional preview cadence and publish preview state before notifying viewers.
- Withdraw stale frames when a preview targets an absent zone.

### Changed

- Preserve manifest identities and sibling resources in imported HTML effect bundles.
- Size effect preview requests to their visible box and release UI compositor layers after entrance animations.

### Upgrade notes

- Use Python client 0.8.1 with the dimension-free layout API. Home Assistant integrations must raise the dependency floor to replace installed client 0.8.0.
- Configure canvas resolution through daemon settings instead of layout fields.

## [0.8.0] - 2026-10-26

### Added

- Studio zone tabs, a device pane, drag and drop with menu equivalents, rig-seeded placement, and Fit.
- Live layout saves with shared undo history for layout, device, and zone operations.
- Daemon-run scene fences and idempotency keys for structural scene-tree writes.
- Python `scene_fence(document)` and `HypercolorPreconditionError.current_fence` support.

### Changed

- Use consistent scene selection and zone tabs across pages, and update the Studio documentation.
- Cache orthogonal LCD sampling, share raw preview frame storage, and skip Bubble Garden shading outside visible bubbles.
- Preserve preview source aspect ratios and scale mixed preview demands consistently.

### Fixed

- Pair scene snapshots with the revision they describe.
- Preserve untouched remote placement fields when queued Studio edits rebase.
- Retain create-and-fill undo receipts when committed move responses are lost.
- Handle GPU allocation and readback failures without retaining stale frame identities.

### Security

- Update zstd to 0.14.3, zstd-safe to 8.2.0, and zstd-sys to 2.1.2+zstd.1.5.7 for RUSTSEC-2026-0391, RUSTSEC-2026-0398, RUSTSEC-2026-0403, and RUSTSEC-2026-0410.

### Upgrade notes

- Deploy the UI and daemon together. Scene ETags now use `"<run_epoch>:<revision>"`; clients should preserve the full value in `If-Match`.
- Remote adapters must accept `Idempotency-Key` and forward `hypercolor-run-epoch`, `ETag`, and `Idempotency-Replayed` responses.
- Python client 0.7.3 cannot extract `current_revision` from the new 412 response. The 0.8.0 client handles it and exposes the full fence. Home Assistant's current `hypercolor>=0.7.0,<0.8.0` pin needs updating to adopt the new client.
- Opt-in GPU timing counters currently expose only the last compositor; combining scene and display counters remains a follow-up.

## [0.7.3] - 2026-10-25

Zone-targeted previews land across the daemon, web UI, TUI, and Python client: multi-zone scenes now preview one zone at a time, and the daemon does preview work only for zones a subscriber actually selects. The release also hardens the render thread against failure churn and pins every Linux CI job to the Ubuntu 24.04 release baseline.

### Added

- ✨ Add `zones` to the `zone_preview` topic config so subscribers name the zones they want, or `["all"]` (defaults to `["all"]`, so existing clients are unaffected) (`9486f9a`, `d9a120b`)
- ✨ Add a zone variant to `interactive_preview` config `target` (`{"zone": "<uuid>"}`) so an interactive lane can render and receive pointer input in a single zone's coordinates (`04df246`, `a0226a8`)
- ✨ Follow one zone in the web UI main preview, picked from the cabinet's zone chips, with the sidebar player steered at the zone the preview shows (`bb61f73`, `20c45fc`, `fa85341`)
- ✨ Preview one zone at a time in the TUI for multi-zone scenes, name it in the dashboard, browser, and fullscreen labels, and cycle it with `[` and `]` (`a7a30bd`, `b96d467`, `9615e9b`)
- ✨ Accept a zone target for interactive previews in the Python client's `websocket.py`
- ✨ Add `FailureLog<K>` in `render_thread/failure_log.rs` to deduplicate persistent render failures by error text and outcome

### Changed

- ⚡️ Stage GPU scaled readbacks and copy CPU zone frames only for selected zones; a zone nobody previews costs no preview work (`1ae0f6c`)
- 🔄 Widen the Python interactive preview `target` parameter to `str | Mapping[str, str]`; string callers keep working unchanged
- ♻️ Open zone preview receivers with their zones and demand so the daemon tracks the union of subscriber selections (`d56d8dd`, `7a08704`)
- 👷 Pin every Linux CI and release job to `ubuntu-24.04` instead of `ubuntu-latest`, matching the Docker glibc 2.39 baseline, and enforce it with a workflow test (`5002688`)
- 👷 Key Linux Rust build caches per runner image via `runnerKey()` so a newer image's objects cannot leak into baseline binaries (`f2af443`)
- 📝 Trim stale macOS manual-release detail from the README and point curl installs at the udev rules commands (`39cc73c`, `9e7a705`)

### Fixed

- 🐛 Darken zone previews when a pause or stop holds output, instead of leaving the last live frame on screen while LEDs sit dark (`1df6efd`, `7d610fd`, `dae5b80`)
- 🐛 Publish sleep, idle-entry, and release static frames to zone previews outside the preview cadence, since a hold never gives a skipped publication a second chance (`97340b0`, `78cdb8b`, `e8a4fe5`)
- 🐛 End a frame in flight on a stop's black frame so an in-flight render cannot republish live content after the lights go out (`b7db7e4`)
- 🐛 Keep a memberless zone from blacking out GPU scenes: zones and outputs without affine placements now project nothing rather than failing admission (`d0bef41`)
- 🐛 Admit CPU scene backing on demand when a GPU-resident scene loses zone textures, replacing the hard "CPU scene composition was not admitted" failure (`b2ff6da`)
- 🐛 Keep zone resources, effect errors, and layer health through a failed scene frame, stopping per-frame teardown and duplicate `LayerHealthChanged` events (`a394669`, `04ae7cc`)
- 🐛 Log a persistent scene render or projection composition failure once, then report recovery with the failed frame count, instead of warning every frame (`0effebc`, `f0e5b74`)
- 🐛 Validate every layer's controls before building effect renderers, so a rejected admission builds zero renderers (`a904226`)
- 🐛 Capture thumbnails only from frames the active effect owns (`58ef219`)
- 🐛 Hold the web UI main preview until its zone is known, keep the zone through a failed scene read, and fall back to the scene canvas when a daemon cannot pick zones (`dc85f8f`, `2c6ab82`, `f869e78`)
- 🐛 Keep interactive previews open through other subscribe acks and address refusals (including refused unsubscribes) to the preview that asked (`b6ca5b2`, `ed9ea83`, `702d441`)
- 🐛 Treat an in-flight GPU readback as a pending frame and fail a scaled readback whose GPU composition fell back (`f24f46b`, `9bf42a4`)

### Security

- 🔒 Move `tokio` 1.54.0 → 1.54.1 for **RUSTSEC-2026-0384** (timer entry race between `Interval::poll_tick` and the multi-threaded time driver; 1.54.0 is yanked) (`016f569`)
- 🔒 Move `ctutils` 0.4.2 → 0.4.5 for **RUSTSEC-2026-0385** (branching on secret values in mask generation and u128 comparison) (`016f569`)
- 🔒 Move `crypto-bigint` 0.7.5 → 0.7.6 for **RUSTSEC-2026-0387** (secret-dependent branches in constant-time arithmetic) (`e7865a2`)
- 🔒 Waive **RUSTSEC-2026-0387** for `crypto-bigint` 0.5.5 in `deny.toml`: it has no patched release and reaches the tree only via `webrtc-dtls` 0.12, where the Hue driver restricts DTLS to `TLS_PSK_WITH_AES_128_GCM_SHA256`, so no ECDHE or ECDSA arithmetic runs on secrets. Drop the waiver once `webrtc-dtls` adopts `elliptic-curve` 0.14

### Metrics

- Total Commits: 76
- Files Changed: 99
- Insertions: +8,728
- Deletions: -939
<!-- -------------------------------------------------------------- -->

## [0.7.2] - 2026-10-21

Ableton Push 2 becomes a full input surface, the render loop now parks when nothing consumes frames, and the render pipeline survives GPU failures by restarting in-process instead of taking the daemon down with it. Fresh installs start on a curated scene, and the default render target moves to 60 fps.

### Added

- Publish Push 2 pad, touch strip, and button input: pads emit `TouchBegan`/`TouchMoved`/`TouchEnded` with velocity as pressure, the strip reports position, and 65 named buttons emit `Button` press/release edges (2733b43)
- Carry the touched segment from driver edge to effect: `DeviceInputEdge::TouchBegan` gains a `segment` name, and `DeviceSurfaceMap::segment_canvas_position()` places touches through the LED outputs of that segment (95542e8, 47ca946)
- Let driver-owned USB transports publish device input through the new `TransportInputSink` trait and `publishes_input` transport binding (e359628)
- **Park the render loop while nothing consumes frames**: an idle daemon with no devices, previews, or captures drops to near-zero CPU and wakes instantly on the first consumer (e3cd0d4, a6cb03b, b3fc8b4)
- Report render health in `/api/v1/system` and `diagnose` with `RenderOutputDemandStatus`, `RenderSupervisionStatus`, `RenderFailureStatus`, and `GpuErrorStatus` (febfb79, ef27ce5)
- Supervise the render pipeline and restart it in-process after a panic, input pump failure, or device loss, with a 5-restarts-per-5-minutes budget and exponential backoff (62598c1)
- Record every thread panic through a process-wide hook; render thread panics persist to `render-failure.json` and survive into the next run's status (74524e3)
- Count and log uncaptured wgpu errors (validation, OOM, internal, device loss) instead of panicking the render thread (3d64f80)
- Seed fresh installs with the **Hyperbloom** scene and a curated favorites list (f24a0c7)
- Read macOS microphone permission without prompting via `microphone_record_permission()` (2dabe76)
- Explain a parked render loop in `hypercolor status` and name what paused it in the render diagnose checks (0ab6828, ef27ce5)

### Changed

- **Raise the default render target from 30 to 60 fps**; the FPS controller still downshifts on budget misses, so slower machines are unaffected (1211994)
- Migrate configs to **schema 7**: `daemon.target_fps` is dropped only when it still holds the retired v6 default of 30, so explicit settings survive (25d105d)
- Give bundled HTML effects a stem-derived id (`hypercolor:html-bundled:{stem}`) so the same effect resolves identically across installs and platforms (5bc6e6b)
- Exit nonzero when the render thread cannot recover, letting systemd, launchd, and the Windows service restart the daemon (1c4249b)
- Reassemble chunked preview frames without WASM copies: per-frame copies into WASM drop from ~1.23 MB to 124 bytes (80057ee)
- Reuse a single RAF closure instead of minting one per preview frame, cutting `Closure` churn from ~67/s to ~0.12/s (8689a3f)
- Unsubscribe preview streams while the page is hidden, so the daemon stops encoding unobserved frames (69382da)
- Take the ambient tint off the frame path with a 1 Hz publication cap and 4° deadband (8c39935)
- Hold render time while a loop is parked so frame-age and stall telemetry stay exact (4b8f617, bb20c6c)
- Resolve touch segment aliases without allocating (c74e9f2)
- Build only the shipped daemon binary for native app releases (254cc63)
- Rename the diagnose output power read to `output_power_snapshot` (340dd2d)

### Fixed

- Keep each display's backdrop on the zone that places it: display outputs now project after all LED outputs per Spec 86 §5.1 (38f2278, d010677)
- Hold every Push 2 contact a device can report at once by raising `MAX_CONTACTS_PER_DEVICE` from 32 to 128 (f00ed25)
- Match touch segments the way LED routing does, exact name first then case- and punctuation-insensitive alias (ea22c7e)
- Never let a superseded input bridge take a device back, and renew an interrupted input lease atomically under the registry writer lock (b030339, a919182)
- Floor held Push 2 pad pressure at its strike velocity so aftertouch cannot collapse it (c1e4b3f)
- Stop system-audio capture from opening the microphone unasked; default-input fallback is refused unless permission is already granted (4b056cd)
- Show a parked render loop as parked rather than as a failing frame rate, and measure render stalls from when frames were due again (c0947cf, 6854715)
- Publish a render restart only together with the failure behind it, clear park telemetry whenever a pipeline starts, and never start a pipeline inside a park it did not enter (5063a4d, b561027, 967a736)
- Resubscribe preview streams after a socket reconnect and only unsubscribe streams that were actually requested (9dc7dd3, 7986662)
- Log reassembled previews that fail to decode, and apply the same reassembly budget to every buffer storage (38fbc9c, e185636)
- Start the ambient drift from the hue CSS already holds (3657a02)
- Trim panic backtrace excerpts correctly: cut at std's short backtrace marker, start at the panicking frame on Windows, and stop skipping at the first unrecognized frame (d8cadbf, 2a978e7, 68359c1)

### Security

- Bump `rustls-webpki` and the webpki root bundles to clear advisories (dfe553b, PR #446)

### Metrics

- Total Commits: 82
- Files Changed: 186
- Insertions: +14,811
- Deletions: -1,013
<!-- -------------------------------------------------------------- -->

## [0.7.1] - 2026-10-20

GPU-resident multi-zone rendering lands from spec 86, the effect authoring loop gains canvas capture plus a live console over CLI/REST/MCP, and the WebSocket gains a monotonic publication clock. Seven RustSec advisories are closed across the dependency graph.

### Added

- ✨ Render multi-zone scenes GPU-resident: each zone samples from its own GPU texture (`75254a9`), Gaussian-area plans sample on the GPU (`7d6686d`), and unassigned fallback outputs sample there too (`3c878d0`)
- ✨ Publish **Studio zone previews** for GPU-resident zones (`c4b0ed7`), with previews queued behind LED work (`b78d07a`)
- ✨ Report per-zone sampling counters on every frame (`237934f`) and warn in `diagnose` when a multi-zone frame holds a zone (`13a7e52`)
- ✨ Add the effect authoring loop: capture the composed canvas over REST and MCP (`9c75087`), journal effect console output with author line numbers (`4e5f043`), serve console and install over MCP (`3ec1d85`), and add `effects capture`, `effects console`, and `effects install` to the CLI (`9d4cc2a`)
- ✨ Add the `effect-livecoding` skill and route authoring through it (`0c90a05`, `e505a6f`)
- ✨ Stamp bus events on a **microsecond publication clock** (`4b44675`), send `mono_us` and the clock epoch on the WebSocket hello (`abe1198`, `bf4988d`), stamp command responses inside the round trip (`a03559a`, `48c3336`), and read both from the Python client (`7df1bca`, `7569cff`)
- ✨ Give device declines their own delivery outcome (`66a930c`) and report declined deliveries in the device output snapshot (`84fb5dd`)
- ✨ Let drivers request a driver-scoped discovery (`4339aa9`)
- ✨ Expose whether a scene's primary zone follows the active layout (`450f048`)
- ✨ Document the multipart upload request bodies in OpenAPI (`b9a7004`)

### Changed

- 🔄 Raise the default **beat threshold** from `0.6` to `1.2` (`40bbd7d`), migrate the retired `0.6` value in config schema 6 (`695bb1b`), and relabel the UI beat slider as a threshold (`e013afb`)
- 🔄 Move config strictness into `HypercolorConfig::deserialize_strict`, which wraps the TOML loader, env/CLI overlays, and REST config writes, and names each rejected key by its full dotted path (`b3febb9`)
- 🔄 Drop `deny_unknown_fields` from the config section types so a client embedding `hypercolor-types` can decode payloads from a newer daemon instead of failing the whole `GET /api/v1/config` decode (`bbc7fb8`); registry section validation stays strict (`5c96f48`)
- 🔄 Render axum extractor rejections as the standard error envelope (`bc52054`, `3cd0af7`) and fence stock extractors with clippy `disallowed_types` (`2547d69`)
- 🔄 Skip durable writes whose bytes are already on disk (`ad2444f`), run one directory barrier per durable write (`588facd`), move scene commit file I/O to the blocking pool (`bb453c4`), and trust the scene service's store receipts per commit (`e74fb7a`)
- 🔄 Run each WebSocket session's commands on a dedicated lane (`a7fd7a4`) and drain a closing session's backlog in order (`dbf54ca`)
- 🔄 Overlap SMBus frame writes of different devices on one bus (`5651dd7`), write only the Aura SMBus LEDs a frame changes (`2a395c8`), and assert Aura DRAM direct mode only when its state is unknown (`5d18019`)
- 🔄 Vendor `utoipa-swagger-ui` 10.0.1 unmodified (`4e8e2b0`) and bump the Rust dependency group across 12 updates (`f3689f5`)
- 🔄 Prune idle incremental directories from the build cache wrapper (`e64085e`, `1140866`) and gate GPU zone, composer, and render-thread tests on the WARP lane (`41513b2`, `7bff627`)

### Fixed

- 🐛 Blend transitions out of multi-zone scenes in LED space (`64013d9`), keep per-zone fade provenance while held LEDs wait (`ac38ff7`), and start interrupting fades from the LEDs' per-zone blend (`328499c`)
- 🐛 Publish GPU samples that finish after a newer dispatch (`d65b9a8`), bound the GPU work a render frame may leave queued (`c9baa19`), and end every render frame's GPU work including early exits (`a372f55`)
- 🐛 Open one GPU device for both render compositors (`1e66eee`) and keep scene preview readbacks across compositor switches (`47419fd`)
- 🐛 Collapse display zones when a device identity remap collides (`81c65f0`), remap display targets minted before driver-scoped fingerprints (`3534947`), and announce device binding migrations on the scene commit (`0cd2482`)
- 🐛 Retire each discovery target's departures from its own scan (`cce7eea`), run driver-scoped scans in their own lanes (`dda72dc`), drain every scan task before shutdown cleanup (`f836e77`), and fence background connects to their lifecycle intent (`d488062`)
- 🐛 Adopt and retire blocks as soon as blocksd reports them (`3696bfa`), report a blocksd negative acknowledgement as a decline (`f371d39`), and fail a binary frame ack byte blocksd never sends (`495ea51`)
- 🐛 Verify identical bytes on disk before skipping a write (`18f2626`), never verify a destination through a final symlink (`d0f01dd`), apply the requested mode before syncing (`a09d214`), and treat an explicit `0000` file mode as a real request (`0ecd937`)
- 🐛 Start the Servo hard-stall clock when the worker starts a render (`f2f7ed1`) and keep WebGL drawing buffers between frame captures (`8ea391c`)
- 🐛 Stop re-applying saved preferences over other clients' applies (`89e5401`), add Studio effect layers in their remembered state (`7a6889d`), keep saved primary-zone placements in the active layout (`fad5874`), and carry only what a Save changed into the shared layout (`1a68ad1`)
- 🐛 Pace display faces on a due-time cadence (`8622226`) and count frames published during a burst interval as fresh (`74b1201`)
- 🐛 Hand-migrate pre-v4 configs onto schema 4 (`d573205`)
- 🐛 Accept a scene read back as its own replacement (`a20281e`); document optional upload parts as absent rather than null (`f3396fe`) and both media types the canvas route returns (`c9918d5`)

### Security

- 🔒 Bump `rustls` to 0.23.46, closing RUSTSEC-2026-0346 (TLS secrets in `Debug` output), RUSTSEC-2026-0347 (buffered application data after ECH rejection), RUSTSEC-2026-0348 (1 GiB pre-auth allocation in Brotli certificate decompression), and RUSTSEC-2026-0349 (unauthenticated `ServerHello` downgrade). rustls reaches the daemon through reqwest, tokio-rustls, tungstenite, the Hue DTLS stack, and Servo (`728d81a`)
- 🔒 Build the vendored `utoipa-swagger-ui` against `zip` 9.0.5, closing RUSTSEC-2026-0367, RUSTSEC-2026-0368, and RUSTSEC-2026-0369. `zip` is a build dependency only and the build script does not call the affected extract APIs, so none was reachable; the bump clears `cargo deny` without advisory ignores (`3055ee7`)

### Breaking Changes

- **WebSocket manifest `schema_version` moves from 2 to 3** for the new top-level `clock` block (`1fd72ae`)
  - No in-repo consumer reads `schema_version`, so the bump changes no in-repo behavior
  - Third-party generators or clients that key on `schema_version` should regenerate against `protocol/websocket-v1.json`

### Metrics

- Total Commits: 215
- Files Changed: 392
- Insertions: +39,862
- Deletions: -2,791
<!-- -------------------------------------------------------------- -->

## [0.7.0] - 2026-10-13

This release detects competing RGB software and reports it in the UI and diagnostics, rebuilds the main UI drag surfaces on captured pointer events (wave 1 of spec 75), and tightens the daemon's network trust model behind a credential authority seam. Config writes now tell you whether they reached disk, and LightScript effects can read device touch and button input. The insertion count is dominated by vendoring `servo-script` 0.6.0 into `vendor/`.

### Added

- Detect **competing RGB software** end to end: a 16-entry conflict catalog in `crates/hypercolor-core/src/device/conflicts/` (OpenRGB deliberately excluded), process inventory on Linux and Windows, daemon scan with ordered results that distinguishes `scan_failed` from absence, REST conflict routes, and the `software_conflicts_changed` WebSocket event (c9033af, b4f3e33)
- Surface conflicts in the UI: a Devices page warning banner, a daemon-driven SMBus support card with a stale-list flag after a failed scan, and app-wide shared conflict state (9312f2c, eaf8241, f6867da)
- Add a **credential authority seam** so downstream builds can supply API credentials: `CredentialAuthority::ceiling()` and `authenticate()` (36dce83)
- Add `--port` to move the daemon's port without pinning interfaces, plus `SupervisedDaemonConfig { listen: DaemonListen }` so the desktop app's daemon follows the configured network mode (ba10898, 7b9b1c5)
- Add `network.allowed_hosts`, `allow_unauthenticated_remote_access`, and `lan_trusted` configuration for LAN exposure
- Expose **device touch input to effects**: `DeviceSurfaceMap::canvas_position` places device touch surfaces on the render canvas, the daemon resolves surfaces per render zone, and `engine.touch` / `engine.deviceButtons` reach LightScript with matching SDK types (a89fbdb, 7fd7fea, 1ee0865, c1a1c34)
- Add the **Touch Ripple** effect, driven by ROLI Lightpad touches (70c7e8c)
- Add optional OSS GitHub release notifications, stored in `release-notifications.json` and polled on a 24-hour interval (1f5228b)
- Report config persistence truthfully: `ConfigMutationResponse.persisted` and `persistence_error`, a `config_persistence` diagnose check, and a CLI warning when a change did not reach disk (8784684, 2d00030, 04f0947)
- Add a `devices.smbus_broker` diagnose check that flags a broker installed but not running (6b7de37)
- Enumerate USB HID top-level collections in the HAL (a67b1be)
- Let UI callers build binary WebSocket frames from a browser `ArrayBuffer` (4197921)

### Changed

- Vendor `servo-script` 0.6.0 unmodified under `vendor/servo-script/`, with `scripts/check-vendored-patches.sh` wired into CI to catch silent drift and to fail when a vendored crate stops resolving to `vendor/` (63c24cd, 1cef3fc, cff07b2)
- Add a single-pointer gesture model (`crates/hypercolor-ui/src/pointer_gesture.rs`) as the shared basis for drag surfaces (8064665)
- Make the SMBus broker log its lifecycle to `logs\smbus-broker.log` and report service status (4ded5c9)
- Run Windows hardware setup in 64-bit PowerShell and tell the user when the SMBus broker does not start (775c4cf, 0f8ab74)
- Warn at startup when the API listens keyless on the network, scoped to the families the serving policy actually admits (89455d7, 72a601b, 42f2333)
- Let bug reports take attachments and document competing-software detection, Export Diagnostics, and the container blind spot (a6e1888, 92a37a4, e34c91b)
- Refresh API and guide docs to match the daemon: LAN and WebSocket origin behavior, MCP and CORS statements, the persisted contract, and the capture exception (15c3dfb, 890f6aa, 4518c1a)

### Fixed

- Drive the **color wheel**, panel splitters, Studio editor panels, Studio layout boxes, and the viewport picker with captured pointer events so touch input works on those surfaces (c83db8e, c79e89b, 32052dd, 301661487, 3b0ff6f)
- Dismiss popovers on `pointerdown` instead of `mousedown`, keep the color picker popover where its position puts it, and keep it open under a live wheel drag (08a96c2, 4302fd7, 5adeec0)
- End drags on chorded release and on detached capture, reconcile preview buttons from the buttons mask, and remove Studio and dashboard window listeners on cleanup (15b4d76, 4d3bfd2, 665ea7b)
- Keep touch press defaults so double-tap still fires `dblclick`, and keep interactive canvas input whole on touch and lost capture (b1903b0, 67161f6)
- Close a revoked WebSocket session with code **1008** and reason `credential revoked` on every exit path, including setup failure, and interrupt its in-flight sends (38e8798, d55a2d1, 79e608d)
- Admit credentialed WebSocket upgrades, carry the session grant into replayed commands, and let a keyless daemon's own pages open a WebSocket (57a6b9b, d75dba2, 45f26e0)
- Drop USB functions with no lighting-capable interface, hide HID functions that carry only consumer controls, and keep hotplug arrivals from joining partial HID data (ed8176a, 81e3cf6, e96734c)
- Lian Li wireless: probe returning receivers before resetting TX, keep TX on the discovered fan channel, recover fans discovered after an empty reconnect, bound probe budget renewal across brief table omissions, and judge receiver absence from its last sighting (540ebe1, 23cbbe7, d82dc64, d237d6e, 5f8a09c)
- Servo runtime: release the extra reference to every script private, collect garbage after sustained script evaluation, and let the batch that opens a GC window reach the source trigger (5f44e50, e0c31a7, b904b73)
- Pin `servo-allocator` back to Servo's version so jemalloc links (87cbb10)
- Keep a lagging config file's error until a write lands and stop a stale retry from overwriting a capture commit (b3671b6, 2fa3344)
- PawnIO broker: unquote the image path, fail a pipeless broker, wait out a squatted pipe instead of stopping, and survive a pipe flood (d3cd2ed, 7b635c6, 7bbfa74)
- Installer: register the SMBus broker even when PawnIO setup fails, and keep the setup log when it cannot be rotated (12643ac, 18a6c89)
- Re-send the LightScript interaction batch after an edge frame (d81742f)
- Recover corrupt update preferences with checks disabled (ff39a06)

### Security

- Add a `HostAllowlist` that checks the `Host` header, the URI authority, and `X-Forwarded-Host`, refusing keyless requests that name a foreign host (`refuse_foreign_host` in `api/security.rs`) (e6f923d, 1694ab4)
- Never grant loopback trust to a relayed request, and never give a public route loopback locality (2967271, dd7bd77)
- Refuse ambient writes from foreign pages on every path and refuse keyless relays unless remote access is open (402bea4, 94299c6)
- Keep public and exempt paths anonymous end to end, withhold the docs exemption from refused declarations, and reserve the MCP mount from public declarations (db098de, 9b4e4a3, 9c158eb)
- Apply per-minute rate limits of **120 / 60 / 6** by route class
- Send CORS headers to bracketed IPv6 loopback origins (7fba4e3)

### Removed

- Retire the desktop app's conflicting-tool detector, including its `sc.exe` and `tasklist.exe` probes and its OpenRGB mislabeling; the daemon's catalog-backed scan replaces it (63c03a1)

### Breaking Changes

- **The desktop app's bundled daemon now follows the configured network mode.** An existing LAN setting opens the app's daemon to the network on upgrade. Review `network.allowed_hosts`, `allow_unauthenticated_remote_access`, and `lan_trusted` before upgrading, and note that a pinned host is the exception to the app's startup steps (7b9b1c5, 2da7d1a, 85e4b18)
- **Keyless requests that name a foreign host are refused**, and relayed requests no longer inherit loopback trust. Reverse proxies must forward an allowed host name or the daemon must be given an API credential

### Metrics

- Total Commits: 170
- Files Changed: 1,176
- Insertions: +321,265
- Deletions: -2,884
- Note: the vendored `servo-script` 0.6.0 tree accounts for the bulk of the insertions
<!-- -------------------------------------------------------------- -->

## [0.7.0-rc.1] - 2026-10-12

This release candidate hardens the daemon's network trust model, adds catalog-backed detection of competing RGB software, and opens device touch surfaces to effects. It also vendors Servo's `script` crate to fix two memory leaks that grew unbounded during long render sessions.

### Added

- ✨ Detect **competing RGB software** against a maintained catalog and expose it over `GET /api/v1/system/conflicts` and `POST /api/v1/system/conflicts/scan`, with a `software_conflicts_changed` WebSocket hint (`c9033af`, `b4f3e33`, `1483c62`)
- ✨ Warn about conflicts in the UI: a dismissible banner on the Devices page, one-line hints on affected device cards, and a Windows SMBus support card driven by the daemon's scan rather than a local guess (`9312f2c`, `eaf8241`, `d706716`)
- ✨ Expose **device touch and button input to LightScript effects** via `engine.touch` and `engine.deviceButtons`, adding `TouchContact`, `TouchCanvasPoint`, `TouchInputEvent`, and `DeviceButtonInputState` to the SDK (`7fd7fea`, `c1a1c34`, `a89fbdb`)
- ✨ Add the **Touch Ripple** effect: fingertip glow scaled by pressure plus a ripple thrown across the rig from the touch's canvas position, targeting ROLI Lightpad (`70c7e8c`)
- ✨ Add a `CredentialAuthority` seam so downstream builds can issue per-client `Read`/`Control` credentials with revocation tokens, without touching `HYPERCOLOR_API_KEY` (`36dce83`)
- ✨ Add `--port` to move the daemon's port for one launch while leaving the configured `[network]` access mode in charge of interfaces (`ba10898`)
- ✨ Report whether a config write reached disk: `persisted` and `persistence_error` on the config mutation response, a `config.config_persistence` diagnose check, and a CLI warning when the file lags the live config (`8f9d9bd`, `8784684`, `2d00030`, `04f0947`)
- ✨ Add a `devices.smbus_broker` diagnose check that distinguishes an installed-but-stopped broker from one that is absent, quoting its exit codes and log path (`6b7de37`)
- ✨ Add optional GitHub release notifications to OSS builds, with manual checks, per-version skip, and opt-out persisted to `release-notifications.json` (`1f5228b`)
- ✨ Add a single-pointer `PointerGesture` model for drag surfaces, giving touch and stylus first-class support across Studio, the color wheel, resize handles, and the viewport picker (`8064665`)
- ✨ Enumerate USB HID top-level collections so the unclaimed-device list reflects what each interface actually drives (`a67b1be`)
- ✨ Let callers build binary WebSocket frames from a browser `ArrayBuffer` (`4197921`)

### Changed

- 🔄 The desktop app's bundled daemon now **follows the configured network mode** instead of forcing `--bind 127.0.0.1:9420`. See Breaking Changes (`7b9b1c5`)
- 🔄 Vendor `servo-script 0.6.0` byte-for-byte under `vendor/servo-script/`, patch it in-tree, and guard it with `scripts/check-vendored-patches.sh` plus a CI job that fails when the crate stops resolving to `vendor/` (`63c24cd`, `1cef3fc`, `cff07b2`)
- 🔄 Warn at startup when the API listens on a non-loopback address with no key and no credential authority, scoped to the address families the active policy actually admits (`89455d7`, `72a601b`, `42f2333`)
- 🔄 Keep conflict scans ordered so a failed scan reports `scan_failed` while retaining the last successful list, rather than collapsing to "no conflicts found" (`8d4374e`, `10108fc`, `0e135e8`)
- 🔄 Dismiss popovers on `pointerdown` instead of `mousedown`, so a touch tap closes them on the first press (`08a96c2`)
- 🔄 Pin `servo-allocator` to `=0.6.0` so jemalloc still links against Servo 0.6 (`87cbb10`)

### Fixed

- 🐛 Release the extra reference to every script private, stopping a `ModuleScript` leak that grew by one per evaluated frame (`5f44e50`)
- 🐛 Collect garbage after sustained script evaluation: compiled bytecode and source bytes do not count toward SpiderMonkey's GC trigger, so long sessions ran for hours without a major GC (`e0c31a7`, `b904b73`)
- 🐛 Recover Lian Li wireless fans reliably: keep TX on the discovered RF channel, probe returning receivers before resetting, judge absence from the last sighting, and bound probe-budget renewal so a flapping fan cannot defer the reset verdict forever (`23cbbe7`, `540ebe1`, `5f8a09c`, `d237d6e`)
- 🐛 Keep the Windows SMBus broker alive and legible: log its lifecycle to `logs\smbus-broker.log`, wait out a squatted or flooded pipe instead of stopping, unquote the broker image path, and report a real stop reason instead of stranding in `START_PENDING` (`4ded5c9`, `7bbfa74`, `7b635c6`, `d3cd2ed`)
- 🐛 Repair Windows hardware setup: run it in 64-bit PowerShell so existing PawnIO is visible, register the broker even when PawnIO setup fails, tell the user when the broker does not start, and keep the setup log when it cannot be rotated (`775c4cf`, `12643ac`, `0f8ab74`, `18a6c89`)
- 🐛 Drive the color wheel, panel splitters, Studio layout boxes, and the viewport picker with captured pointer events, ending drags on chorded release and detached capture (`c83db8e`, `c79e89b`, `3016614`, `3b0ff6f`, `15b4d76`)
- 🐛 Reconcile interactive preview buttons from the `buttons` mask on every move, so a second button pressed mid-drag registers and an intermediate release does not stay held (`4d3bfd2`, `6043d97`)
- 🐛 Remove Studio and dashboard window listeners on cleanup; Leptos handles leaked one listener per mount, and a stale handler could panic on `Ctrl+Z` after leaving Studio (`665ea7b`)
- 🐛 Drop USB functions with no lighting-capable interface and hide HID functions carrying only consumer controls, so the unclaimed list stops advertising devices Hypercolor cannot drive (`ed8176a`, `81e3cf6`)
- 🐛 Keep hotplug arrivals from joining partial HID data (`e96734c`)
- 🐛 Keep a lagging config file's error until a write lands, and stop a stale retry from overwriting a capture commit (`b3671b6`, `2fa3344`)
- 🐛 Re-send the LightScript interaction batch after an edge frame (`d81742f`)
- 🐛 Recover corrupt release-notification preferences with checks disabled, preserving the user's opt-out intent (`ff39a06`)

### Security

- 🔒 **Never grant loopback trust to a relayed request**. A reverse proxy on loopback forwarding `X-Forwarded-For: 127.0.0.1` previously earned anonymous control (`2967271`)
- 🔒 **Refuse keyless requests that name a foreign host**. Requests riding ambient authority must now name the daemon by IP literal, `localhost`, a machine or mDNS name, or an entry in `web.cors_origins` / `network.allowed_hosts`, closing a DNS-rebinding path. `X-Forwarded-Host` is checked the same way (`e6f923d`, `1694ab4`)
- 🔒 **Refuse ambient writes from foreign pages on every path**, extending the `Sec-Fetch-Site` and `Origin` CSRF guard to keyless LAN listeners (`402bea4`)
- 🔒 **Refuse keyless relays unless remote access is open**, so a local proxy in front of a default daemon cannot smuggle remote clients in (`94299c6`)
- 🔒 Keep public and bearer-exempt paths anonymous end to end: they always report non-loopback locality and carry no `CredentialGrant`, even on replayed WebSocket commands (`dd7bd77`, `db098de`, `d75dba2`)
- 🔒 Reserve the MCP mount, `/api/v1/docs`, and `/openapi.json` from extension public-route declarations, with segment-aware path matching (`9c158eb`, `9b4e4a3`)
- 🔒 Close a revoked session with **code 1008** (`credential revoked`) on every exit path, including setup failure, and interrupt its in-flight sends (`38e8798`, `d55a2d1`, `79e608d`)
- 🔒 Send CORS headers to bracketed IPv6 loopback origins (`7fba4e3`)

### Removed

- 🔥 Retire the desktop app's own conflicting-tool detector, including `ConflictingRgbTool`, the `KNOWN_RGB_CONFLICTS` lists, and the `sc.exe` / `tasklist.exe` probes. The app now reads the daemon's catalog-backed scan, which also stops mislabeling OpenRGB as a conflict (`63c03a1`)

### Breaking Changes

- **A LAN network setting now opens the desktop app's daemon on upgrade.** The app previously hardcoded `--bind 127.0.0.1:9420`, so a configured LAN mode had no effect. The supervisor now passes `--port` and lets `[network].access_mode` choose interfaces.
  - Upgrade notes: if you selected LAN mode before upgrading and want to stay local, switch to Local before the first launch on 0.7.0. To keep LAN access, choose Protected and set `HYPERCOLOR_API_KEY`; a keyless LAN daemon accepts control from any device on the network and advertises over mDNS.
- **`web.cors_origins` no longer restricts authenticated WebSocket clients.** A valid key in `?token=` or `Authorization` now admits an upgrade from any `Origin`.
  - Upgrade notes: use credential scope and revocation to limit key-holders. Origin allowlisting still applies to anonymous upgrades.
- **Keyless requests are rejected unless they name an allowed host.**
  - Upgrade notes: if a keyless daemon sits behind a proxy or is reached by a custom DNS name, add that name to `network.allowed_hosts`.
- **Relayed requests to a keyless daemon are refused by default.**
  - Upgrade notes: set `network.allow_unauthenticated_remote_access: true` or choose `access_mode: "lan_trusted"` to keep a reverse-proxy deployment working.
- **Public and bearer-exempt routes always see an anonymous caller.**
  - Upgrade notes: extensions declaring public routes must not branch on `is_loopback()` or read an optional `CredentialGrant`; both are now stripped before the handler runs.

### Metrics

- Total Commits: 167
- Files Changed: 1,163 (the newly vendored `servo-script` crate accounts for roughly 925 of them and nearly all insertions)
- Insertions: +320,972
- Deletions: -2,817
<!-- -------------------------------------------------------------- -->

## [0.6.3] - 2026-10-09

This release opens a **device input** path so driver-owned hardware can feed touch and button events back into effects, adds two new hardware drivers, and reports daemon startup progress to the desktop app. Windows installs now upgrade in place instead of reinstalling.

### Added

- ✨ Add **device input** end to end: a device-attributed touch and button vocabulary (`hypercolor-types/src/device_input.rs`), a demand-gated publisher registry (`hypercolor-core/src/input/device.rs`), routing alongside host input, and daemon-side offers that follow driver demand (4d81d32, 9dc4123, be17e63, 6e5aa79, spec 82)
- ✨ Publish ROLI touch and button input from `blocksd` on a subscribe-only connection, with normalized coordinates, pressure, and SDK button names (9951f6b)
- ✨ Drive the **Razer Kraken Ultimate** over its memory-access protocol (87e4c7b, spec 83)
- ✨ Drive the **Lian Li Universal Screen 8.8" LCD**, including a WinUSB transport path (5bb1daf, spec 84)
- ✨ Answer `/health` with startup progress while the daemon is still starting, advanced per compiled compositor pipeline and through effect scan and extension hooks (35e96d7, 719af0b, 7146e3e)
- ✨ Sample resident memory on macOS and Windows for the Settings system panel (02c4e3a)
- ✨ Map OpenRGB detectors to the USB ids they claim, generated into `detector_usb_ids.toml` (cf82a9e)
- ✨ Report transient write failures and their streak length from the output queue (e425271)
- 👷 Warm the release profile cache in R2 from `main` every night (c1e9e6a)

### Changed

- 🔄 Withhold only the devices a native driver can actually claim from OpenRGB, treating vendor-wide native protocols as vendor claims (e5c912c, 304625b)
- 🔄 Fork the NSIS installer template and pin `tauri-cli` for reproducible Windows bundles (6c8b44e)
- 👷 Pin the Rust toolchain to 1.99.0 and raise MSRV to 1.95 for atomic `try_update` (effd212, 00ca1a4)
- 👷 Bump Tauri to 2.12.1 without moving the `windows-rs` edges that split `wmi` (b9c7745, ce58000)
- ♻️ Sweep clippy findings from the 1.99 toolchain across the workspace (5e8557b, a8619ce)
- 🔧 Lint and test the macOS session crate in CI (df767a0)
- 📝 Drop the macOS notarization hold notices now that macOS shipped (fdce748, f55aebd)

### Fixed

- 🐛 Upgrade Windows installs in place instead of reinstalling, replacing every file and never blocking `/S` (3fedae9, b3a5b48, 7676dfe)
- 🐛 Accept padded hidapi output writes on Windows, where a short write can hide behind a leading zero (29d1e66, 4ae1479)
- 🐛 Wait on daemon startup progress in the app and allow retrying a failed start, treating first output as a sign of life (ea1307d, 7fa6ac6, 9b07880)
- 🐛 Keep reconnect backoff growing across flaps and keep driver-requested reconnects out of flap tracking (57f840e, f5a0a6a, 895a342)
- 🐛 Reconnect on transient write streaks, surface flapping, and claim the most severe write failure per device (4f7b4d0, eb1369b)
- 🐛 Release host capture and device input demand on every pump exit (4b9997e, 14907e6)
- 🐛 Cap `blocksd` event and reply lines at 64 KiB so an unterminated peer cannot grow the reader (274af46, f91e77b)
- 🐛 Keep an aborted Blocks input stream from publishing into its replacement's leases (f38b445)
- 🐛 Name unclaimed USB vendors from a curated VID table and keep hubs and audio-only functions out of the unclaimed view (0610e25, a4ba01d)
- 🐛 Keep the Settings uptime advancing with a shared live helper (da441a4)
- 🐛 Keep the Windows installer art sharp at every display scale (c9fa2f3)
- 🐛 Stop doubling the vendor in rig-setup support titles and stop a missing service from muddying the restore log (28364d3, 5c32a60)

### Security

- 🔒 Allow `If-Match` through CORS so native app writes are not blocked by preflight (6c8e747)

### Metrics

- Total Commits: 93
- Files Changed: 311
- Insertions: +18,846
- Deletions: -1,491
<!-- -------------------------------------------------------------- -->

## [0.6.2] - 2026-10-07

This release fixes the Windows startup stall that made 0.6.1 unusable on fresh installs, drops Intel Mac support in favor of Apple silicon, and prepares the workspace for publication on crates.io. The dashboard's live gauges and the remote preview stream also now run at their intended cadence.

### Added

- ✨ Add `--withdraw-macos` mode to the Homebrew formula renderer so a release can ship Linux-only while Apple notarization is pending, with a fatal `NotarizedMacosBuildRequirement` dependency and a disabled cask instead of pointing users at stale builds (2ab7d5d, 439078e)
- ✅ Add a Windows DX12 WARP GPU lane that requires (rather than skips) SparkleFlinger GPU tests, including a dedicated pipeline warmup test that compiles shaders through the shipped FXC compiler (fd078b9, cd7ead0)
- 👷 Add a shared sccache layer backed by Cloudflare R2 so release and main builds start warm instead of exhausting the Actions cache budget, with read-write credentials scoped to main only (cd42479, a6cd41b, e01cafd)

### Changed

- ♻️ Rename the CLI package from `hypercolor-cli` to **`hypercolor`** so a future crates.io release carries the product name. Nothing is published to crates.io yet, so `cargo install hypercolor` does not work. The directory stays `crates/hypercolor-cli/` and the lib target remains `hypercolor_cli` (0c1872f)
- 🔨 Make the workspace publishable on crates.io: internal path dependencies now carry explicit versions, and `hypercolor-daemon`, `hypercolor-app`, and `hypercolor-windows-helper` are marked `publish = false` (61661fe)
- 🔨 Move bundled data inside the crates that ship it: builtin attachments to `crates/hypercolor-core/attachments/`, OpenRGB detectors to `crates/hypercolor-openrgb-host/data/detectors.toml`. `build.rs` now fails loudly when the attachment set is missing (32432ef)
- 👷 Key the Windows target archive by dependency set instead of per-commit, cutting repeated ~19.5 GB cache saves on every main run (a0d256f)
- 🔧 Let the Homebrew formula advance on Linux without waiting for a notarized macOS build, and keep the catch-up path idempotent on re-run (3f5f5c5, 5318a1c)
- 🔧 Check all targets in the macOS CI lane and run Rust tests when the release installer scripts change, closing two coverage gaps (1380d87, 9aef0b9)
- 👷 Build only the `.app` in the macOS dev bundle, removing `hdiutil` from the signing path (b3bd7b2)

### Fixed

- 🐛 Fix the Windows startup stall: skip workgroup zero-init in the area SAT scans, which FXC expanded into per-element stores and added roughly 17 seconds per kernel. Fresh 0.6.1 installs exceeded the health check timeout and reported "Hypercolor connection is unavailable" (302de9f)
- 🐛 Publish preview frames per fps slot rather than per rounded-up millisecond; a 30 fps request was delivering 15-19 fps on VP8 tracks (a3ac27c)
- 🐛 Step dashboard gauge averages once per metrics sample so a source locked to its target stops freezing mid-convergence (for example, an engine gauge stuck at 53.3 fps instead of settling at 60) (1abe8ef)
- 🐛 Clock dashboard smoothing off every metrics message instead of gating on payload equality, which stalled gauges when the daemon sent identical frames (10bc236)
- 🐛 Keep the dashboard uptime pill advancing between status fetches rather than freezing at the value captured on connect (1216879)
- 🐛 Refuse Intel Macs in `get-hypercolor.sh` and `install-release.sh` before downloading, while still resolving Rosetta shells to the native arm64 build (98dce8e)
- 🐛 Refresh changed source timestamps after cache restore, invalidate artifacts with missing or malformed source metadata, and keep refreshed times strictly newer on hosted runners with skewed clocks (7f6501d, 0d3ff16, 42f905a, 45ff093)
- 🐛 Keep compiling when the sccache remote storage check fails, falling back to local disk instead of failing the job (e36eaa1)
- 🐛 Fix the macOS test build broken since the wgpu 30 bump by unwrapping the mapped range in the screen capture test, and gate the unused capture cache owner constructor behind its feature (1569cc7, fc3e5e4)
- ✅ Wait for layout workflows to finish instead of racing a deadline in the daemon cancellation test, and give display readbacks room on slow adapters (8487ab5, c679cc4)

### Removed

- 🔥 Remove macOS x86_64 (Intel) builds. Release artifacts ship arm64 only, the Homebrew formula and cask declare `depends_on arch: :arm64`, and the Intel CI check lanes are gone. macOS 26 Tahoe is the last release supporting Intel hardware (91997c5, aad3e36)

### Breaking Changes

- **Intel Macs are no longer supported.** Hypercolor for macOS requires Apple silicon on macOS 15.2 or later.
  - Homebrew refuses the install at pre-flight; curl installers error out before downloading.
  - Existing Intel installs should be removed with `brew uninstall --cask hypercolor-app` or `brew uninstall hypercolor`, or by deleting the app from `/Applications`. Do not reinstall 0.3.2 or older builds from the releases page.
- **CLI crate renamed from `hypercolor-cli` to `hypercolor`.**
  - The rename prepares for a crates.io publish that has not happened yet, so `cargo install hypercolor` does not work. Release packages and installers still ship the `hypercolor` CLI.
  - Downstream crates that depend on the library through a git or path entry add `package = "hypercolor"` to it; `use hypercolor_cli::` paths are unchanged. A version-only entry needs the crates.io publish.
- **Bundled data paths moved** out of the top-level `data/` directory into `crates/hypercolor-core/attachments/` and `crates/hypercolor-openrgb-host/data/`. Build tooling that referenced the old paths needs updating.

### Metrics

- Total Commits: 61
- Files Changed: 199
- Insertions: +5,327
- Deletions: -3,500
<!-- -------------------------------------------------------------- -->

## [0.6.1] - 2026-10-01

Ship the Windows VC++ runtime alongside every binary that needs it, fixing installs that silently failed on machines without the redistributable. Also adds a headless Docker runtime for server deployments and reworks the Servo worker to run on wakeups and a render-tick clock instead of polling.

### Added

- ✨ Add a persistent headless Docker runtime packaging the Linux release payload with the web UI, CLI, and bundled HTML effects: unprivileged execution, keyed network access, XDG storage in one volume, Mesa surfaceless rendering by default, and an optional host GPU overlay via `packaging/docker/compose.gpu.yaml` (bd82dd4)
- ✨ Add `just docker-build` and `just docker-test` recipes plus a container smoke test (`scripts/tests/docker-smoke.mjs`) that proves Servo rendering, animated WLED DDP delivery, saved-state resume, and graceful shutdown on an isolated network (bd82dd4)
- 👷 Build and publish native amd64 and arm64 release images from verified release bundles, gated on the full release checks, with `latest` tag protection across concurrent runs (b4cfd81)
- 📝 Add `docs/content/guide/docker.md` covering Compose setup, persistence, GPU upgrades, WLED networking, and host integration tradeoffs; link it from the install guides (b4cfd81)
- ✅ Add an NSIS installer DLL-closure check (`scripts/check-windows-dll-closure.ps1`) that reads import tables only and fails the build when a shipped binary imports a VC++ runtime DLL that is not beside it (c57d347, c0abf91)

### Changed

- ⚡️ Drive the Servo worker from Servo `EventLoopWaker` wakeups and a latched condvar instead of 1ms polling, and start frames from the worker's render tick through a wrapped `RenderingContext`/`RefreshDriver` rather than a free-running 120Hz timer thread (3a7754c)
  - Debug-build benchmark at 640x480/60Hz over 600 frames: Bubble Garden script eval 2.13ms → 0.13ms and worker frame time 3.7ms → 1.2ms; Digital Rain eval 2.17ms → 0.55ms and worker frame time 3.6ms → 1.4ms. These are debug-build figures and do not carry over to release builds unmeasured.
  - Render ticks now wait up to 2ms for an animating page that still owes a frame, backing off after three misses and re-arming when a frame arrives
- 🔄 Copy `msvcp140`, `vcruntime140`, and `vcruntime140_1` from the build toolset redist into the Windows bundle root and `tools/`, preferring `VCToolsRedistDir` when set, and fail staging on an unknown target instead of defaulting to x64 (c57d347, c0abf91)
- 🔄 Stop the `HypercolorSmBus` broker and wait up to twenty seconds for it to reach Stopped in both the pre-install and pre-uninstall hooks, so silent and `/UPDATE` upgrades no longer overwrite a running service (859bbd6)
- 🔧 Clear the NSIS output directory before each Windows build so the closure check and upload only ever see the current build's installer (c0abf91)
- 🔨 Pin the Nix flake to release 0.6.0 (36b6227)

### Fixed

- 🐛 Refuse GL imports across mismatched GPUs: the pooled importer now compares GL device and driver UUIDs against `VkPhysicalDeviceIDProperties` before allocating shared memory, failing with the new non-transient `DeviceUuidMismatch` fallback reason (code 27) so Auto mode backs off to CPU readback instead of importing garbage (d8bdaa3)
  - Sides that cannot report UUIDs, or report zeroed ones, skip the check; the loader now requires the two `GL_EXT_memory_object` getters the query needs
- 🐛 Fix the Windows daemon failing its health check and respawning every twenty seconds on machines without the VC++ redistributable, which affected every Windows release to date (c57d347)
- 🐛 Fix the DLL closure check passing vacuously when `llvm-objdump` failed or extraction found no binaries, and extend the must-ship-beside rule to legacy and debug runtimes such as `msvcr120` and `vcruntime140d` (c0abf91)
- ✅ Repair the feature-gated raw GL import fixture for the wgpu 30 API changes and serialize the six fixtures behind a process-wide lock so `cargo test` no longer deadlocks without `--test-threads=1` (4212036)

### Upgrade Notes

- Windows upgrades from 0.6.1 onward are the first where the SMBus broker holds files open; the stop-and-wait hooks land in the 0.6.1 uninstaller that those upgrades run
- Docker deployments should start from `packaging/docker/compose.yaml` and layer `compose.gpu.yaml` only when host render nodes are exposed

### Metrics

- Total Commits: 14 (10 non-merge, 4 merges)
- Files Changed: 33
- Insertions: +1,894
- Deletions: -73
<!-- -------------------------------------------------------------- -->

## [0.6.0] - 2026-09-30

Managed Linux release installs land as their own crate with recorded authority, probation and rollback, the daemon gains state history and a persistent audit trail, and the Lian Li L-Wireless and Ableton Push 2 drivers get acknowledgement-paced output. The release also ships a Nix flake, a reworked signed macOS lane, and a large dependency refresh.

### Added

- ✨ Add the `hypercolor-install` crate driving Linux installs through one replayable orchestration with recorded roots, elected managed authority, candidate probation, rollback reports and unreferenced-release cleanup (d58286a, 6748ee6, 0d3b113)
- ✨ Add a Nix flake with a binary package and a NixOS module, plus CI that builds the flake and pins it after each release (a71c3d3, 200cf4b)
- ✨ Keep rolling previous generations of every daemon-owned store and record state-changing requests in a persistent audit log exposed through `/api/v1/system/audit` (d747311, 960fa0a, f4ea3ab)
- ✨ Support a host-installed HTTP/WebSocket transport and strict browser CSP in the shared UI through the new `remote_bridge` module (a0c4779)
- ✨ Play the Remote canvas preview as video over bridge contract 2 and count preview frames received, displayed and dropped (191f133, 6b28db0, 76b50c1)
- ✨ Run managed services through a stable launcher sandbox and add the `__launch` command that managed units start (b200a49, 1b85070)
- ✨ Inventory durable stores and ship the inventory as a release file for tooling (0f407ac, 721e951)
- ✨ Log Push 2 firmware, power source and uptime at connect, and report a stalled MIDI output from the kernel backlog (065c368, b57e72d)
- ✨ Add a macOS signing selftest and a notary status workflow (58d15d5, 9b0d796)

### Changed

- 🔄 Move the release installer out of `hypercolor-cli` into `hypercolor-install`, leaving release compatibility decisions to other tools (3438c84, de6c63e)
- 🔄 Rework the macOS release lane: sign artifacts in their own job, bound each notarization wait at thirty minutes, and publish the release without waiting on Apple (a48d642, e32fd20, a2e2f6c)
- 🔄 Overlap release validation and reuse macOS binaries in CI (#298)
- 🔄 Refresh workspace, UI, SDK and Python dependencies, including utoipa 6, Servo 0.6, `dirs` 7, `nix` 0.31, `tokio-tungstenite` 0.30, `mdns-sd` 0.21, `tao` 0.37, wasm-bindgen 0.2.129, Playwright 1.63 and Bun 1.4.2
- 🔄 Pace Lian Li L-Wireless RGB over a sliding window of echoed frame tags, judging backlog and staleness against the observed status cadence (718268f, 60a82c1)
- 🔄 Drop the systemd CPU and memory caps from the daemon units (c9aa037)
- 🔄 Retire Linux-first framing across specs, design notes and README, and open the README with the lockup banner (7e4449e, 5b272ae, e1035c8)
- 🔄 Isolate test state: sandbox the daemon e2e harness, relocate lifecycle directories, and separate the Playwright stack's state and connection environment (09e0cc2, f9a4875, 5afa950)

### Fixed

- 🐛 Repair installation and automate package publishing (#285)
- 🐛 Isolate empty application state storage in the daemon (#300)
- 🐛 Write Push 2 raw MIDI messages whole or not at all, pace LED output on device acknowledgements, and pack touch strip LEDs as the interface manual specifies (49f9049, cca0275, 712f199)
- 🐛 Reset a wedged L-Wireless dongle through its partner, rest fans past their TX resets and reconnect, and bound resends by unresolved transfers (56596ff, 1761203, fb55138)
- 🐛 Report the served identity version from `/health` and treat epoch-normalized UI mtimes as unknown age (9a5b131, acf0e64)
- 🐛 Restore observed device names when clearing overrides (0470c70)
- 🐛 Let named connection settings beat the profile in the CLI (0c5c0ba)
- 🐛 Load the variable Satoshi font from a CDN that actually serves it (313f2ba, fc3d94d)
- 🐛 Keep the application asset base correct under a Remote bridge and keep the JPEG preview moving when the worker cannot (030f1c9, 198ed4b)
- 🐛 Restore jemalloc as the daemon's global allocator and turn WebGL back on for the Servo 0.6 renderer (3a3b7c6, bfa967c)
- 🐛 Put the signing keychain on the codesign search list, keep macOS artifacts world-readable, and publish only this build's DMG (0f2e625, a143c57, 16435db)
- 🐛 Create the daemon state directories before the Nix unit starts and create the service's writable directories before its sandbox (58f4175, 465a02a)

### Security

- 🔒 Bump rustls to 0.23.45 for RUSTSEC-2026-0285 (f277f2b)
- 🔒 Run the UI correctly under a host-enforced strict CSP (`require-trusted-types-for 'script'`) through a scoped `hc-static` Trusted Types policy in the vendored tachys patch, with `scripts/check-ui-html-sinks.sh` gating raw HTML sinks in CI (a0c4779)
- 🔒 Verify macOS release signatures on a user's Mac before installing (50ce855, 8ddcab3)
- 🔒 Refuse public directories another account can write and require trusted ancestry above every recorded install root (c0d5b07, 947343d)
- 🔒 Drive systemd through the user manager's private socket instead of a shared bus path (21bc3e1)

### Removed

- 🔥 Remove the vendored `midir` fork in favor of upstream midir 0.11 (f280e10)
- 🔥 Drop the JPEG profile from the Remote canvas preview now that it plays as video (191f133)
- 🔥 Drop workspace dependencies no crate inherits (e48137f)

### Breaking Changes

- **Linux releases must declare the managed package contract.** Non-macOS releases without it are refused at install time (f2f6c0b, 84fbb3f).
  - Rebuild releases with the current `scripts/dist.sh`; see `docs/content/guide/linux-release-installs.md` for what a release declares about your data.
- **Managed Linux installs use a recorded, retained topology** with elected authority, probation and an explicit release unit rather than a launcher indirection (5dc38a0, 6a15616).
  - Existing installs are adopted on the next `hypercolor install`; `--uninstall` removes releases from the recorded roots, including an interrupted upgrade.
- **Install internals moved** from `hypercolor-cli::install` to the new `hypercolor-install` crate (3438c84).
  - Update any direct imports; the CLI surface is unchanged.

### Metrics

- Total Commits: 307
- Files Changed: 1,144
- Insertions: +97,595
- Deletions: -27,077
<!-- -------------------------------------------------------------- -->

## [0.5.1] - 2026-09-10

Studio control edits retain panel state, device assignments gain automatic
saving and shared undo/redo history, and wireless fan upkeep restores the
latest RGB frame.

### Added

- Add atomic membership edits through `POST /api/v1/scene/members/edit`, with
  a required numeric `If-Match` revision and canonical before/after receipts.
- Add generated Python client bindings for membership transactions.
- Add browser and daemon regression coverage for assignment history, pending
  edits, navigation, offline output restoration, and control-widget stability.

### Fixed

- Preserve scroll position, focus, and disclosure state while Studio and
  Effects controls receive value updates. Rejected edits restore server values
  without rebuilding the widgets.
- Save device assignments immediately and replay assignment and layout edits
  in chronological undo/redo order. Placement drafts still require Save.
- Cancel superseded history operations without leaving Studio stuck in Saving,
  and preserve unrelated newer state during replay.
- Preserve output metadata and attachment identity during atomic zone moves
  and offline membership restoration.
- Narrow resize-handle and search-field CSS transitions to avoid unnecessary
  animation of inherited scrollbar colors.
- Restore cached Lian Li wireless RGB after fan-speed upkeep, including black
  frames from pause and stop. Packet and live transport checks pass; physical
  confirmation of rainbow-flicker removal remains pending.

## [0.5.0] - 2026-09-08

This release productizes the **OpenRGB fallback** into a managed, native-first bridge with its own host crate, guided setup, and coverage reporting, and lands the **Lian Li TL LCD and L-Wireless** driver family on a new shared display encoding layer. The UI gains browser-neutral HTTP and WebSocket transports, and user-facing agent skills now ship in the release bundle.

### Added

- ✨ Add the `hypercolor-openrgb-host` crate: binary detection, SDK server probe, per-platform install hints, Linux permission checks, managed detector partition, and a headless launch spec (`58ae245`, `bdd1148`)
- ✨ Supervise a loopback OpenRGB server from the desktop app with a pure planning function and coordinated local lifecycle ownership (`84573d9`, `b0aab8f`)
- Add guided OpenRGB setup and diagnostics over REST, MCP, and CLI, including `hypercolor diagnose --check openrgb` and managed server lifecycle commands (`b623b45`, `85aaa02`, `ea5b654`)
- ✨ Record unclaimed USB devices from the scanner and hotplug, and serve them alongside a device coverage join through new API contracts and `devices unclaimed` / `devices coverage` subcommands (`101b8f2`, `29eb89c`, `a0b006a`)
- ✨ Add the wired Uni Fan TL LCD panel driver, the Lian Li L-Wireless controller, the wireless LCD receivers, and a pure-Rust **tinyuz** codec for wireless RGB payloads (`cadf4d1`, `555be27`, `6cec46e`, `820a1e0`)
- ✨ Add the shared display encoding layer in `crates/hypercolor-hal/src/display/` with repack and keepalive support, plus companion USB command routing (`d09df01`, `8cac475`)
- ✨ Make display mounting a device setting and turn faces with the screen's mounting rotation, exposed in device detail and Studio (`1ca37f1`, `4b94fb9`, `755e263`)
- ✨ Inject browser-neutral HTTP and WebSocket transports in `hypercolor-ui`, with cancellable incremental requests, bounded multipart, and browser `Blob` sources (`cc562f6`, `8ee6415`, `714e465`)
- ✨ Add the `rig-setup` user skill: case and rig specs, `gen_layout.py`, `coverage.py`, `request_support.py`, and an O11D example rig routed through the bridge (`754e631`, `b39e6c6`, `8fd9f1e`)
- ✨ Publish `ConfigChanged` from the config manager and `LayoutChanged` from the layout domain, repair, and binding migration (`0ce5bcd`, `5c63202`)
- ✨ Add LUMI key lighting to the blocksd bridge (`ed50c81`)
- ✨ Surface a screen's default face in Studio (`0c511a5`)
- ✨ Add optional driver-host hooks: `DeviceBackend::connected_device_metadata`, `DriverRuntimeActions::request_reconnect`, and `DriverHost::runtime_handle`, all with default implementations so existing drivers are unaffected (`4f39bf1`, `a23eb12`, `92e56ac`)

### Changed

- 🔄 Move `hypercolor-control` from `.agents/skills/` to top-level `skills/` next to `rig-setup`, splitting contributor skills from user skills. Relative symlinks at `.agents/skills/hypercolor-control` and `.agents/skills/rig-setup` were left in place, so hosts scanning `.agents/skills` keep resolving the old paths from a checkout (`aef328e`). Both user skills ship in the release tarball under `share/hypercolor/skills` (`ab02881`)
- ♻️ Make the display segment the one source of display truth: the `Display` topology hint now carries its payload format, `DeviceInfo::display_surface` is the single accessor, and `sync_display_capabilities` rewrites the capability summary from the segment so the two cannot disagree (`e341366`)
- ♻️ Move Corsair LCD framing and Push 2 display encoding onto the shared display engine, then sweep dead and duplicated code from the display stack (`43f6129`, `62dbcd9`, `b51e708`)
- ♻️ Share one OpenRGB SDK link per endpoint through a reconnecting task, pace writers to `target_fps` with a detector-class table, and apply user-approved zone sizes on connect (`3eca248`, `21b218a`, `c777fb7`)
- 🔄 Guard native ownership against bridge routes and reconcile driver output backends on config changes (`54a539e`, `f0cd560`)
- 🔄 Merge object patches against current settings on config PATCH (`fac1a68`)
- 🔄 Carry a per-command response plan with a tolerance through the USB actor, and let descriptors declare a placeholder serial quirk (`6369d31`, `3a614e7`, `f3af71a`)
- 👷 Rework the Rust build cache action: retained workspace builds, source-mtime invalidation, owned sccache lifecycle, and partitioned macOS workspace and capability checks (`0f4d7f7`, `3ff3bcb`, `98953bc`)
- 👷 Bump the rust group across 77 crates plus `wgpu` 30 and `toml` 1 on every target, the `ui-rust` group (14), `sdk-bun` (3), `e2e-npm` (2), and the `github-actions` group (5) (`863097b`, `5f6af1d`, `c49f265`)
- 📝 Rewrite the OpenRGB fallback docs around native-first coverage, distinguish hand-run OpenRGB from the managed server, and add Spec 80 (Lian Li TL LCD/wireless) and Spec 81 (OpenRGB productization) (`fc02e18`, `4721604`, `e0952fe`)
- ⚡️ Keep dense Studio canvas interactions smooth (`62102a0`)

### Fixed

- 🐛 Recover invalid OpenRGB sessions, refresh idle endpoint policy, restore empty zones, release endpoint pins when connection attempts cancel, and order endpoint retirement through socket closure (`cc6b6b3`, `51f4fc9`, `f27309c`, `9ecb3c3`)
- 🐛 Honor Hue RGB streaming and refresh live entertainment channel topology, merging brightness correctly (`6705a4f`, `08761d8`)
- 🐛 Remove saved controllers without leaving layout ghosts, and require registry evidence before Studio deletes a saved device (`3eac4d1`, `6397966`)
- 🐛 Refuse to guess between indistinguishable HID panels, counting devices by path (`d199401`, `e47a9db`)
- 🐛 Arm wireless streaming once and stream fans at 30 fps, and send the wireless RGB transfer the way the receivers read it (`75d3a6e`, `4f08969`)
- 🐛 Keep a device's resolved shape across shapeless rescans, keep identical rediscovery revision-neutral, and keep primary-zone members across restarts (`52fa22b`, `6d0353d`, `47a11d8`)
- 🐛 Drain a retried command's leftover response reports (`7b3a3f3`)
- 🐛 Preserve declared roots and user service ownership in packaging, support independent application and asset mounts, and validate the new user skill asset root (`fa36364`, `a3ec3e5`, `6e45354`)
- 🐛 Correct Linux installer detection: absent systemd service properties, retained directories, managed icons, lazy launcher discovery, and identity through the current system resource (`231ef82`, `0a9c84b`, `d0e4d5f`, `d02a2a5`, `1dc6937`)
- 🐛 Preserve WebSocket frame and lifecycle semantics, buffered event order, and closed cleanup after socket errors; reject browser-normalized remote paths (`c52a40d`, `6363a5b`, `a24a5ce`, `673f6e0`)
- 🐛 Preserve TL fan geometry in physical LED order, and let bridged strip slots accept fan and ring templates (`92347cd`, `d049fe7`)
- 🐛 Stop Studio inline fields from committing twice on close and preserve output stacking during hover (`825f088`, `ce1ea36`)
- 🐛 Keep unclaimed USB inventory current on hotplug and scope shared-bus exclusion (`8cfffb3`, `c98e8ed`)
- 🐛 Serialize SMBus discovery with live output (`d863fa3`)
- 🐛 Let default-face deletes reach orphaned preferences, refetch devices when a known device reconnects, and keep zero-LED attachment slot ids unique (`eeb1016`, `312bfca`, `74889c9`)
- 🐛 Support diagnostics builds without builtin drivers (`f346e81`)

### Removed

- 🔥 Remove `DeviceColorFormat::Jpeg`; JPEG never described an LED byte order and now lives in the display segment's `format` field (`e341366`)
- 🔥 Remove `DeviceBackend::write_display_frame` and `write_display_frame_owned` (`4f39bf1`)
- 🔥 Drop the unwired display settings hook and the unvalidatable static-image path from the TL LCD (`9f58df5`, `3f9ab58`)

### Breaking Changes

- **`hypercolor-driver-api`: `DeviceBackend` display writes collapse to one method.** `write_display_frame` and `write_display_frame_owned` were removed, leaving `write_display_payload_owned(&self, id, Arc<OwnedDisplayFramePayload>)` as the single display write. The old JPEG-only fallback that dispatched from the owned payload is gone.
  - Out-of-tree backends must remove implementations of the retired trait methods and implement `write_display_payload_owned`, branching on `payload.format` themselves. Keeping the retired methods in a trait implementation causes a compile error. A backend that leaves the replacement method at its default returns `DeviceError::Unsupported` for display writes.
  - The reconnect and metadata additions in the same release (`connected_device_metadata`, `DriverRuntimeActions::request_reconnect`, `DriverHost::runtime_handle`) are **opt-in**: all three ship with default implementations (`Ok(None)`, `anyhow::bail!`, and `None` respectively), so nothing must be implemented to keep compiling.

- **Display geometry and payload format move into the display segment (Rust consumers only).** `DeviceColorFormat::Jpeg` was removed and `DeviceTopologyHint::Display` gained a `format: DisplayFrameFormat` field (`e341366`).
  - Rust code matching on `DeviceColorFormat::Jpeg` or constructing `DeviceTopologyHint::Display` must be updated; read geometry and format through `DeviceInfo::display_surface` rather than reconstructing them.
  - Wire clients are unaffected: the new hint field serde-defaults to JPEG so stored layouts and older clients keep deserializing, `DeviceCapabilities::has_display` and `display_resolution` remain as the API's summary (rewritten from the segment by `sync_display_capabilities`), and `SegmentTopologySummary` is unchanged.
  - Display rotation and mounting are **new** surfaces, not relocated ones. Clients that want them should regenerate against the current schema (`87b785c`, `ac00431`).

### Metrics

- Total Commits: 254
- Files Changed: 552
- Insertions: +60,071
- Deletions: -11,679
<!-- -------------------------------------------------------------- -->

## [0.4.0] - 2026-09-01

macOS becomes a first-class capture and input platform, the REST surface collapses onto a canonical resource model rooted at `/api/v1/system` and `/api/v1/scene`, and the workspace splits platform code into dedicated crates. Installation, code signing, and daemon ownership are now transactional and attested on both macOS and Linux.

### Added

- ✨ Add a native macOS capture and host-input stack: `hypercolor-macos-capture` (ScreenCaptureKit streams, picker, IOSurface mailbox, screenshot reference), `hypercolor-macos-input`, `hypercolor-macos-media`, and `hypercolor-macos-session`, with GPU import and Metal reduction in `hypercolor-macos-gpu-interop` (see `docs/specs/79-macos-screen-capture-and-host-input.md`)
- ✨ Add macOS daemon ownership and TCC attestation: the `hypercolor-macos-owner` crate (launchd adapter, guard coordination, journal, retained-code validation), plus daemon-side `macos_launcher_authority`, `macos_service_identity`, and the `macos_tcc_canary` harness with receipts and validation lifecycle
- ✨ Add a transactional installer under `hypercolor-cli/src/install/` with per-platform executors, payload manifests, staging trees, proofs, and rollback, backed by `hypercolor-platform-fs` handle-relative tree replacement and new `install_payload`/`install_transaction` test suites
- ✨ Add release signing and packaging plumbing: `scripts/sign-macos-artifacts.sh`, `scripts/macos-dev-signing-identity.sh`, `scripts/verify-macos-deployment-target.sh`, `packaging/macos/*.entitlements.plist`, and `packaging/macos/signing-manifest.tsv`
- ✨ Add the `hypercolor-color` crate (transfer functions, blending, encoding, hex parsing) with a shared oracle in `sdk/shared/color-vectors.json`, plus generated SDK `color-prelude` and `glsl-prelude` so Rust, TypeScript, and GLSL agree on color math
- ✨ Add a topic-based WebSocket layer: `api/ws/topics.rs`, `api/ws/manifest.rs`, the `hypercolor-ws-manifest` binary, `protocol/websocket-v1.descriptions.json`, golden frame fixtures under `tests/fixtures/ws/`, and a client-side registry with backoff in `hypercolor-leptos-ext`
- ✨ Add a daemon domain service layer under `hypercolor-daemon/src/domain/` (scene, scene tree, zone, layout, display, effect identity, device binding, diagnostics, spatial) with dedicated service test suites
- ✨ Add platform-neutral crates carved out of the daemon, core, and driver-api: `hypercolor-persistence` (from `daemon/src/persistence.rs`), `hypercolor-driver-support` (from the deleted `driver-api` `control_apply`, `control_surface`, `net/*`, `support`, `validation` modules), `hypercolor-gpu-frame`, `hypercolor-worker-retention`, `hypercolor-linux-input`, `hypercolor-linux-session`, `hypercolor-pipewire-interop`, `hypercolor-windows-session`, and `hypercolor-windows-telemetry` (#220)
- ✨ Add live config sections and redaction to the config API (`api/config/live/{audio,capture,input,render}.rs`, `api/config/redaction.rs`) plus a typed `config_registry` and `GET /api/v1/config/schema`

### Changed

- 🔄 Split the daemon HTTP surface into `api/routes/*` with a single typed error path (`api/error.rs`, `api/envelope.rs`) and merge discovery plus runtime telemetry into `GET /api/v1/system`, replacing `GET /api/v1/server` and `GET /api/v1/status`
- 🔄 Make `/api/v1/scene` the single owner of live render state, fold power and brightness into `GET`/`PATCH /api/v1/output`, and add `POST /api/v1/scenes/snapshot` so saved lighting snapshots are scenes (`daemon.start_scene` replaces `daemon.start_profile` in config schema version 5)
- 🔄 Report layout and brightness outcomes from `POST /api/v1/scenes/{id}/activate` alongside the activated scene
- 🔄 Rename device LED regions to **segments** across REST responses, identify paths, and internal vocabulary; scene render zones keep their existing names
- ♻️ Rename the renderer's `render_groups` module to `render_zones` and split it into projection, reconcile, retention, scene assembly, and render-pass units
- 🔄 Split the monolithic config type into `hypercolor-types/src/config/*` (root plus per-section modules) with an `extensions` flatten catch-all that preserves unmodeled top-level sections verbatim across saves
- 🔄 Decode every Python client response through the generated OpenAPI models; the handwritten msgspec mirrors are gone, so a field the daemon stops sending fails the decode instead of arriving as `None`
- 🔄 Import legacy `profiles.json` entries into scenes on first startup and retire the source only after the scene write is durable (`daemon/src/profile_import.rs`, `path_migration.rs`)

### Fixed

- 🐛 Preserve macOS capture through repick failures and fence interrupted capture recovery (356fa03, ac563f6)
- 🐛 Track live IOSurface ownership, select IOSurface storage by GPU family, and retain capture owners in GPU caches (a779b0d, e97b602, 2c4a94c)
- 🐛 Retain native screen leases through GPU completion and invalidate screen publications coherently (2ce483b, 6492bba)
- 🐛 Service macOS capture UI on the main thread, admit the first capture surface, and order capture lifecycle delivery (ea06477, fb7f3b9, 7eb2662)
- 🐛 Bind protected input actions to exact executors and require protected control authority for capture (2a12031, 5645e81)
- 🐛 Bind trusted UI to verified daemon sessions and stop exact macOS daemon owner incarnations (b881c79, 88bd416)
- 🐛 Preserve canonical pointer scroll events in the Servo bridge and legacy wheel units in the SDK (268c1fc, ec5dfc5)
- 🐛 Preserve complete WebSocket contracts in the Python client (8fc11c1)

### Security

- 🔒 Isolate macOS signing credentials in release workflows, with transport tests under `scripts/tests/macos-signing-secret-transport-tests.sh` (0c70949)
- 🔒 Redact protected config and system selections for callers without control authority (`api/config/redaction.rs`, `api/security.rs`)

### Removed

- 🔥 Remove the `hypercolor-tray` and `hypercolor-leptos-ext-macros` crates; tray supervision moved into `hypercolor-app` (#220)
- 🔥 Remove profiles end to end: REST routes, CLI commands, `profile_store`, shared types, WebSocket fields and events, the MCP `set_profile` tool, and the `hypercolor://profiles` resource
- 🔥 Remove the `[dbus]`, `[tui]`, and `[features]` config sections and the top-level `include` key; none reached a consumer, and existing files keep loading with the retired keys preserved through the extension catch-all
- 🔥 Remove effect layout association routes and the `effect-layouts.json` store; scene `layout_id` is the successor
- 🔥 Remove singleton live-effect routes, `/scenes/active`, `/scenes/deactivate`, the nested `/scenes/{id}/zones/*` mutation tree, and `/library/presets/{id}/apply`
- 🔥 Remove logical-device, binding, rebind, device metrics/debug, sensor-item, memory-diagnostics, screenshot-mount, and attachment catalog/category/vendor REST routes
- 🔥 Remove the unimplemented multi-room model: `SpaceDefinition`, `RoomDimensions`, `RoomAdjacency`, `Wall`, and `SpatialLayout.spaces`
- 🔥 Remove the platform-mirrored contracts `InputSourcePlatformStatus`, `MacosInputTelemetry`, `MacosArchitecture`, `MacosAuthorizationState`, and `MacosProtectedSourceState`

### Breaking Changes

- **Live render state is the `/api/v1/scene` tree.** Read real zone and layer ids from `GET /api/v1/scene`, patch through `/scene/zones/{zone}/layers/{layer}/controls`, stop with `POST /scene/clear`, and return to the default scene with `POST /scene/deactivate`. Structural mutations may use the scene `revision` as `If-Match`; control patches never do. Never synthesize a layer id from a zone id.
- **`GET /api/v1/system` replaces `GET /api/v1/server` and `GET /api/v1/status`.** Read runtime fields under `data.status` and public daemon identity under `data.identity`. Anonymous remote clients still receive the identity; the status block needs read authority.
- **Preset apply is effect-scoped only.** Use `POST /api/v1/effects/{effect}/presets/{preset}/apply`; library preset routes provide storage and CRUD only.
- **Effect error fallback and runtime snapshots use zone names.** The fallback value is `clear_zones`, and runtime session snapshots store default scene content under `default_scene_zones`. Schema version 4 config migrates the old `clear_groups` value once; schema version 5 config and unversioned runtime snapshots reject the retired group-named spellings.
- **Route renames.** `GET /api/v1/audio/devices` becomes `GET /api/v1/system/audio-devices`; display preview becomes `/displays/{id}/frame`; capture picker becomes `PUT /capture/source`; playlist stop becomes `POST /library/playlists/deactivate`. Retired paths answer 404 (79f08cb)
- **Power and brightness are one resource.** `GET`/`PATCH /api/v1/output` carries `{power, brightness}`, replacing `/output/power`, `/settings/brightness`, and `/effects/pause`|`resume`. `{"power":"paused"}` preserves the live tree and holds outputs at the off frame.
- **Attachment dry-runs fold into `PUT /devices/{id}/attachments` with `validate_only`**, and profiles embed through `GET /devices?include=attachments`.
- **MCP `stop_effect` is removed.** Clear a zone with `clear_zone` and patch live layer controls with `adjust_controls` (#218)
- **Config sections `[dbus]`, `[tui]`, `[features]` and the top-level `include` key are no longer modeled.** They load and round-trip through the extension catch-all but have no effect; `include` never merged a file.
- **Device fingerprints and portable driver identities gained namespaces.** Hardware may appear once under its new identity and require re-adoption. `device-aliases.json` schema version 1 is no longer loaded: back it up, remove it, then rescan to rebuild the schema version 2 overlay.
- **Python: `discover_devices()` takes `targets` instead of `backends`**, honors `wait`, and returns the status-tagged union of `DiscoveryScanningResponse` and `DiscoveryCompletedResponse`.
- **Python: `get_audio_spectrum()` is typed `NoReturn`.** It always raised; spectrum snapshots exist only on the WebSocket stream.
- **Python: the `Layout` alias and handwritten resource mirrors are removed.** Import `SpatialLayout` from the shared spatial contract and the generated types from `hypercolor.models` (`Device` -> `DeviceSummary`, `Driver` -> `DriverSummary`, `ControlSurface` -> `ControlSurfaceDocument`, `Preset` -> `EffectPreset`, `OutputState` -> `OutputResource`, and so on). `get_state()` and the `Device.enabled` convenience property are gone with them.
- **SDK: `InputData.available` and the `dev` CLI command are removed.** Read `routed` and `healthy`; use the Bun workspace `dev` script for package watch builds.

Upgrade notes:

- Regenerate OpenAPI-derived clients so they consume `SceneDocument`, `ZoneResource`, real layer ids, and `OutputResource`.
- Point pause/resume integrations at `PATCH /api/v1/output` and read status from `GET /api/v1/output`.
- Existing `effect-layouts.json` files are deliberately left orphaned; set `scene.layout_id` explicitly for scenes that should select a named layout.

### Metrics

- Total Commits: ~420 (enumerated from `git log v0.3.2..HEAD`, merge commits included; not confirmed with `git rev-list --count`)
- Files Changed: 2,775
- Insertions: +405,648
- Deletions: -173,520
<!-- -------------------------------------------------------------- -->

## [0.3.2] - 2026-08-15

Global output power becomes a first-class daemon concept, bundled and saved presets merge into a single effect-scoped stack, and a trusted in-process API bridge lands for local callers. Persistence now reports durability explicitly, and the build system gains a cache-aware wrapper plus a pressure-triggered target GC.

### Added

- ✨ Add the global output power resource at `GET /api/v1/output/power` and `PUT /api/v1/output/power`, backed by `OutputPowerMode` (`running`, `paused`) and `OutputPowerStatus` (`running`, `paused`, `stopped`); pausing holds outputs at their off frame while **preserving live scene state** (978096e)
- ✨ Add a unified per-effect preset stack: `GET /api/v1/effects/{id}/presets` returns bundled and saved presets as `EffectPresetSummary` with `EffectPresetOrigin` and an `editable` flag, and `POST /api/v1/effects/{id}/presets/{preset_id}/apply` applies one to an optional zone (3c52120, ac2a201)
- ✨ Add `TrustedLocalApi` and `TrustedLocalWebSocket` in `crates/hypercolor-daemon/src/api/local.rs`, letting in-process callers run daemon requests at `AccessTier::Control` without a network hop or API key; paths are validated against `/api/v1/*` and absolute URLs, authority headers, and traversal are rejected (e057ce3)
- ✨ Add stable identifiers for bundled presets via `PresetId::stable(name)` so effect-scoped preset selections remain durable across reloads (ea42c20)
- ✨ Add Python client methods `get_output()`, `set_output(...)`, `get_effect_presets(effect_id)`, and `apply_effect_preset(...)` on async and sync clients, backed by the canonical `OutputState` model (ac2a201, d642543, f471fa1)
- 👷 Add `scripts/cargo-target-gc.sh` with the `hypercolor-cargo-target-gc` systemd user service and timer for pressure-triggered target reclamation, dry-run by default and always preserving dirty worktrees (4b3c4ee)
- 👷 Add `scripts/cargo-cache-lock.rs` build-lock supervisor with signal forwarding and TTY handoff, plus `just` recipes `debug-build`, `build-wrapper-test`, `cargo-gc-test`, and the `gc*` family (64e14a6, 9d7bdb1)
- ✅ Add `crates/hypercolor-daemon/tests/trusted_local_api_tests.rs`, `crates/hypercolor-types/tests/output_tests.rs`, and shell test suites under `scripts/tests/` for the cache wrapper and target GC (e057ce3, aeeefc0)

### Changed

- 🔄 Guard session power transitions with a `transition_generation` counter so in-flight fades and reconnect scans abandon themselves when superseded, making replayed or late updates idempotent (978096e)
- 🔄 Make preset identity server-authoritative: the UI consumes the unified stack and `resolve_legacy_preset_id()` migrates older `bundled:*` ids (7e2d927, 9a57d8d)
- 🔄 Return `AtomicWriteCommitResult` from `persistence.rs` with `FailedBeforeReplacement`, `ReplacementVisibleButNotDurable`, `DurableWritten`, and `Superseded`, so a parent-directory fsync failure after a successful rename no longer collapses into success (05f98f6, 78b7df7)
- ♻️ Rework Cargo debug profiles: dev and preview dependencies drop to `debug = false`, workspace crates move to `line-tables-only`, and a new `debugging` profile (`inherits = "dev"`, `debug = "full"`) is the only way to get full dependency symbols; per-package `debug = 0` overrides were removed so the wildcard wins (36e8e30, 0ea4e63)
- ⚡️ Route Trunk and Cargo through a shim that injects `build.target-dir` instead of exporting `CARGO_TARGET_DIR`, keeping sccache hits stable across isolated targets, and normalize checkout paths with `SCCACHE_BASEDIRS` (64e14a6, 9d7bdb1, c8689c3)
- 🔧 Skip the `compat`, `sdk`, and `ui-test` matrices on docs-only merges and share one absolute target dir between the main build and the Tauri bundle step (3921d75, d1559f8)
- 📝 Rebuild the docs site on the app's brand assets and motion tokens, with class-based code themes (`github-light`, `one-dark-pro`), a margin-marker heading anchor template, and styled leads, pagination, cards, and task lists (455c3ed, 5a02ca5, 9ff82d1, 77bd8a7)
- 🔄 Bump SDK and E2E dependencies: `typescript` `^6.0.3` → `^7.0.2`, `@clack/prompts` `^1.6.0` → `^1.7.0`, `@biomejs/biome` `2.5.2` → `2.5.6`, `@playwright/test` `1.61.1` → `1.62.0`, `ws` `8.21.0` → `8.21.1` (5befbcc, 5566ac9)

### Fixed

- 🐛 Keep RAF-driven Servo capture clocks moving on quiet pages by setting `emit_frame_timing` and dispatching `LightScriptFrameUpdate::TimingScript` in `frame_queue.rs` (238f53f)
- 🐛 Wait for CPU reducer worker threads to initialize before probing screen-capture fanout allocation (df2b1da)
- 🐛 Accept media uploads above Axum's default multipart body limit and return a proper `413` via `multipart_error_response()`, sizing the route limit from the library's 2 GiB cap plus bounded framing overhead (1d66f43)
- 🐛 Acknowledge favorite and config sync updates only after persistence commits, return the exact installed snapshot, and keep deleted tombstones across favorite revisions (e75e33a, 69dd8d7)
- 🐛 Report an `OutputCadence` derived from target FPS with `with_max_frame_silence(KEEPALIVE_INTERVAL)` in the WLED backend (978096e)
- 🐛 Retry Windows delete-pending file locks in WLED tests (a9f8c94)
- 🐛 Fall back to a styled monogram in `vendors.rs` when a device vendor mark fails to load instead of rendering a broken image (43f23f9)
- 🐛 Reject duplicate bundled preset identities at load and normalize preset control whitespace without regex escape hazards in `normalizePresetKey()` (d26cbe8, d96e1fe, 25067d6)
- 🐛 Enforce a reclaim grace period before artifact sweeps and avoid oversized Cargo GC fallback deletions (54e07bd, 4317a44, 2b71a61)
- 🐛 Make docs search work: load the Elasticlunr library and index separately, recover from transient index failures, derive section labels from the URL path, and restore focus on close (f253b40, 2079da7)
- 🐛 Give mobile a working navigation surface via the `nav-hamburger` toggle and stop wide tables and the nav from overflowing (cf77e7d, 241d2f1)
- 🐛 Isolate portable lock helper compilation and place the nextest target directory after its subcommand (74ef48b, cc7b9e0)

### Removed

- 🔥 Remove client-side preset matching (`crates/hypercolor-ui/src/components/preset_matching.rs` and its tests); preset identity now comes from the daemon (7e2d927)

### Breaking Changes

- **Python `pause_rendering()` and `resume_rendering()` return `OutputState`** instead of `MutationResult`
- **Tray menu ids split**: `PAUSE_RESUME` became `PAUSE_OUTPUT` and `RESUME_OUTPUT`, and the command changed from `TogglePause` to `SetPaused(bool)`
- **`PresetTemplate` gains a required `id` field.** Rust consumers must supply an id (`hypercolor_types::library::PresetId::stable(name)`); the generated Python `preset_template` model changed shape
- **Duplicate bundled preset identities are rejected.** `crates/hypercolor-core/src/effect/loader.rs` raises `duplicate bundled preset id: ...` and `install_effect()` wraps it in `ApiError::internal(...)`, so `POST /api/v1/effects/install` returns `500`

Upgrade notes:

- Migrate stored `bundled:*` preset references to the stable identifiers returned by `GET /api/v1/effects/{id}/presets`
- Give each HTML effect `preset` a `preset-id` and verify ids stay unique after whitespace normalization; `validate` flags collisions before upload
- Handle `ReplacementVisibleButNotDurable` separately from `DurableWritten` when inspecting atomic write results
- On Linux, run `just gc-install` for the daily target GC timer (dry-run by default; `just gc-apply` to reclaim)
- Build with `cargo build --profile debugging` when full dependency debug symbols are needed; dev and preview builds no longer carry them

### Metrics

- Total Commits: 77
- Files Changed: 257
- Insertions: +13,490
- Deletions: -1,935

## [0.3.1] - 2026-08-11

A cross-platform input and capture release. Host keyboard and mouse capture lands behind an explicit consent gate on Linux (evdev) and Windows (Raw Input), Windows gains a Desktop Duplication screen-capture crate, and the screen pipeline is rebuilt around exact publication plans with transactional capacity admission. The web UI collapses to Studio-only navigation with a mobile-responsive shell, and daemon persistence becomes transactional and durable on Windows.

### Added

- Add the **interactive input pipeline** (spec 71): typed input data model, host `[input]` consent gate, WebSocket privacy rules, evdev host capture, and shipped udev uaccess rules (`0a6cbf1a`, `210563bb`, `29704a3e`)
- Add `hypercolor-windows-input`, a Raw Input interop crate, plus a Windows host input source and one shared key inventory wired into the daemon with honest degradation reporting (`ab88979f`, `e7f4524e`, `410ee5a7`)
- Add `hypercolor-windows-capture`, a Desktop Duplication capture crate with D3D11 GPU reduction, descriptor-keyed readback, and wgpu surface bridging (`43c4d38a`, `3522852e`, `f5b7710a`)
- Add monitor enumeration over the API at `GET /api/v1/capture/monitors`, with capture settings reduced to on, monitor, and a disclosure (`b3e900d3`, `eebc6a6d`)
- Add SDK input support: `sdk/packages/core/src/input` module, an input-reactive effect capability, and the `Keystrike` interactive showcase effect (`b159f32f`, `613a9a1d`)
- Add browser-preview input injection: a focused preview canvas drives interactive effects over the `input_inject` WebSocket message with no host capture permission, though the handler still requires a **control-tier WebSocket authorization** (`245e987a`, `32fad660`)
- Add inline cover artwork for 40 bundled effects, embedded at build time at 960px and served by the daemon (`b4bbd657`, `16e6671b`, `25e40b83`, `e0bae710`)
- Add **portable device identity**: typed identity claims on every discovery carrier, portable key pins persisted in `device-aliases.json`, and orphaned layout bindings re-bound over `GET /api/v1/devices/bindings` and `POST /api/v1/devices/rebind` (`3dd54801`, `c89f41c4`, `a446fb50`)
- Add a durable driver inventory store persisted independently of runtime state (`9f88ab01`, `e0385736`)
- Add `hypercolor-platform-fs` for atomic, durable state-file replacement on Windows (`1033f4a1`, `946df5f6`)
- Add `screen_capture_capacity` to the `SystemStatus` payload on `GET /api/v1/status`, reporting physical reservations, publication budgets, analysis extent, and worker capacity; `admission_enforced` is `false` where no capacity plan is installed (`732c6de7`, `fc502bf4`)
- Add a mobile-responsive web UI (spec 75): bottom-nav shell, mobile-first headers and effect/media views, compact phone dashboards, and mobile-only nav destinations (`a4939c07`, `048eed1b`, `eb94ef19`, `334bde9b`)
- Add input health surfaces to the UI: access banner, source-health and routing panels, and a dedicated input settings section (`bb8d89c5`, `02ceec5c`)
- Add wide and chunked preview wire frames with a byte-bounded latest queue and connection-scoped interactive preview lanes (`6497af66`, `118af090`, `aa6c2703`, `648eb04a`)

### Changed

- Promote **Studio** to the only navigation entry and drop the legacy page flag (`d753a927`)
- Rebuild screen capture around exact publication plans, ticket-scoped ledgers, and typed demand, with CPU and GPU reducers that handle arbitrary source resolutions (`78b5ff3a`, `104390d9`, `e3d603a7`)
- Remove arbitrary canvas, preview, and capture cadence ceilings across layout, renderer, simulator, and config (`9ac3e8f9`, `1f8084a9`, `56b208bb`)
- Make daemon persistence transactional: layouts, scenes, profiles, display preferences, and runtime state now reserve, commit, and roll back instead of best-effort writing (`1d4e2860`, `81007d9a`, `4f6735a7`)
- Normalize the device-settings key space to **schema v2**, with quarantine and rebind inheritance honored (`3198c353`, `c7e37cbf`)
- Rename `windows_admission_enforced` to `admission_enforced` and return the capacity block on all platforms instead of gating it to Windows (`732c6de7`)
- Add scalable GPU area and summed-area-table sampling, pooled CPU screen uploads, and incremental CPU layer transforms in the renderer (`c3b555db`, `987522d2`, `b4982b4b`, `fb8ea562`)
- Upgrade the Servo embedder stack to 0.4.0 (`ba596b55`)
- Default the Windows renderer GPU to DX12 and use the native Windows HID backend (`d4596591`, `a29252ba`)
- Promote saved presets into the effect catalog (`24d92038`)
- Rework settings to read as a product rather than a config editor, consolidate dashboard telemetry into one Performance strip, and compact the sidebar chrome (`f3b6e90d`, `ff4fb732`, `5b9724e0`, `0390a43d`)
- Rewrite the guides, API references, and hardware pages against the current tree, and refresh all UI and TUI screenshots (`c06e1232`, `4be3cf82`, `e447e712`)
- Split the release build so Servo LTO stays out of the rest of the workspace, and share sccache across worktrees (`d56fb9ba`, `5610261e`)

### Fixed

- Budget the Hue connect deadline for the whole bridge handshake instead of a single request (`956eddf5`, `f7de8678`)
- Pace Push2 MIDI writes and bound palette sysex to stop a firmware wedge (`364b6633`)
- Fall back to cpal when PulseAudio cannot answer, and make audio reconfiguration real-time safe (`0c52e158`, `d09a9f3f`)
- Send ENE delays in-batch over SMBus and stop forcing PawnIO SMBus polls onto the kernel sleep timer (`6c8fe8bd`, `b6b433e2`)
- Register the SMBus broker during Windows install and re-probe the Windows CPU temperature reader (`d89177dd`, `bac7d609`)
- Connect devices placed only through a scene zone, and resync connectivity on scene activation off the hot path (`2607914a`, `20a63869`)
- Stop letterbox detection from eating the whole frame and keep the screen downscale at the source aspect ratio (`93bf8a0f`, `05c1251e`)
- Stop raising frame-encode threads to render priority (`8923ecdc`)
- Summarize WebSocket slow-consumer drops instead of logging each one, and stop exact-plan retry warnings from flooding the log (`87e37ca7`, `12907ee2`)
- Preserve unknown top-level config sections across saves (`b0114f01`)
- Replace state files atomically and durably on Windows, honoring filesystem identity and rejecting superseded snapshots (`1033f4a1`, `dd6aa1af`, `86f4234b`)
- Route bundled presets to the zone instead of a dead endpoint and resolve card artwork by effect id rather than a guessed slug (`5d2de3f5`, `932a17f5`)
- Prune default faces, preferences, and learned discovery targets when a device is deleted (`1674dc13`, `18a2576f`)
- Stop presenting the Apache license as an installer EULA and ad-hoc sign the macOS app bundle instead of building unsigned (`31e14a5d`, `a186e364`)
- Move input uaccess rules before `systemd` seat-late so device permissions apply (`ceb18a8e`)
- Stream Nanoleaf external control to an injectable UDP port (`660f0653`)

### Security

- Gate host input capture behind explicit user consent, with capture health and remediation surfaced so a denied device is visible rather than silently missing (`0a6cbf1a`, `1dd7507c`)
- Bound Windows Raw Input payload reads to the record rather than the buffer, and bound the record walk to the union arm actually read (`40175f83`, `ba5e963f`)
- Close Raw Input lifecycle races and stop delivering every batch to core twice (`5040d66b`, `cef4cd05`)
- Never capture screen content for screen-mirroring effects when generating cover artwork (`003a5794`)
- `getInputData()` reports input declaration, routing, health, freshness, and degradation independently. Recent keyboard or mouse activity no longer implies source availability.
- Route conduct and security reports through GitHub's private reporting flow (`6c047eb2`)

### Removed

- Remove the legacy Displays, Assets, and Layout pages along with their feature flag; Studio is the only workspace (`d753a927`)
- Remove the simulator UI journey E2E suite and `crates/hypercolor-app/src/resources.rs` with its tests (`d7fc98a9`, `d753a927`)
- Remove the legacy SDK canvas resolution warning (`3eebfcd9`)

### Deprecated

- `InputData.available` now means `routed && healthy` and remains as a
  compatibility alias. Read the explicit lifecycle fields instead.

### Breaking Changes

- **`SystemStatus.screen_capture_capacity.windows_admission_enforced` is now `admission_enforced`.** Update any client reading the old key; the field is present on every platform and reports `false` when no capacity plan is installed.
- **Device settings keys are normalized to schema v2.** Existing entries are migrated on load, but external tooling that wrote raw `device-settings.json` keys must be updated to the v2 key space.
- **Legacy UI routes are gone.** Bookmarks or automation pointing at the Displays, Assets, or Layout pages should target Studio instead.
- **Preview WebSocket transport is negotiated (v2).** Clients that decode preview frames must handle wide and chunked frames; regenerate the Python and TypeScript clients from the checked-in protocol before upgrading.

### Metrics

- Total Commits: 527
- Files Changed: 819
- Insertions: +188,678
- Deletions: -15,247
## [0.2.1] - 2026-07-15

First public release of Hypercolor, a cross-platform RGB LED orchestration daemon with a GPU-accelerated render pipeline, multi-vendor hardware support, and a full effect authoring SDK.

### Added

- ✨ Scaffold the entire **Cargo workspace** with 25+ crates: `hypercolor-core`, `hypercolor-daemon`, `hypercolor-types`, `hypercolor-hal`, `hypercolor-cli`, `hypercolor-tui`, `hypercolor-ui`, `hypercolor-app`, `hypercolor-tray`, `hypercolor-driver-api`, and platform GPU interop crates (dde4391, 89dbf22)
- ✨ Implement the **Sparkleflinger render pipeline** with CPU and GPU (wgpu) compositor backends, scene transition crossfades, render group isolation, deferred GPU zone sampling, and admission-controlled frame pacing (06eba59, abbc6b9, c5f09097)
- ✨ Add **multi-zone scene system** with per-zone effect assignment, layer stacks, blend modes, media layers (image, animated WebP, Lottie, video, stream URLs), and snapshot mutation guards (0c8d7ae, 59587d4, afc80d7)
- ✨ Add **Servo (embedded browser) HTML effect renderer** with LightScript runtime, GPU import pipelines for Linux (Vulkan/GL), macOS (IOSurface), and Windows (ANGLE/D3D11), multi-session support, and circuit breaker fault isolation (001cea9, 4883d3e, c7f0603, 548fd71)
- ✨ Ship **33+ SDK effects** across canvas, WebGL, and GLSL renderers with the `@hypercolor/create-hypercolor` scaffolding CLI, declarative `effect()` and `canvas()` APIs, preset templates, control groups, and curated cosine palettes (011c94c, 6476e42, 670c548)
- ✨ Add **7 display faces** (Neon Clock, Pulse Temp, Sensor Grid, SilkCircuit HUD, Now Playing, Spectrum, System Pulse) with the Face SDK, descriptor-aware layouts, hermetic vendored fonts, and atmosphere effects (c1600c2, e92355, 583ee5c)
- ✨ Implement **hardware drivers** for Razer (USB HID, scroll wheel, Seiren V3, Blade laptops), Corsair (Lighting Node, iCUE LINK, LCD, Bragi peripherals), ASUS Aura (USB + SMBus/DRAM), Lian Li Uni Hub (ENE/TL/legacy), Dygma (Focus serial), PrismRGB, QMK (OpenRGB protocol), Ableton Push 2 (MIDI + display), ROLI Blocks, and Nollie (Gen1/Gen2/NOS2/Stream65/Legacy) (57c294d, a17c350, 327783e, 0564b64, 935e73d)
- ✨ Add **network device drivers** as isolated crates: WLED (DDP/E131, RGBW, fuzzy dedup), Philips Hue (DTLS entertainment streaming, bridge pairing), Nanoleaf (UDP streaming, topology refresh), Govee (LAN multicast, cloud v1 API key pairing, rate limiting), and OpenRGB fallback bridge (fdedbfc, d13bcb5, faa7ed7, c1917512, 4c36331)
- ✨ Add the **unified driver module API** (`hypercolor-driver-api`) with extensible config registry, dynamic control surfaces, typed actions with confirmation prompts, device pairing flows, presentation metadata, and protocol catalog capabilities (45edd5c, 3eea2da, caa9f74)
- ✨ Build the **Leptos 0.8 CSR web UI** with Luminary (SilkCircuit) design system, Studio composition page with multi-zone tree, layout editor with undo/redo, display face management, device pairing modal, effect controls, preset library, viewport designer, media gallery, WebGL/WebSocket preview, and WebSocket auto-reconnect with exponential backoff (5d2f5b5, c6f2c2b, 996bcec, 901bc70)
- ✨ Add the **Ratatui TUI** with 60fps rendering, Kitty/Sixel/halfblocks live preview, motion effects (border pulse, ambient bleed, breathing, crossfade), HSL color picker, spectrum-reactive borders, resizable split panels, mouse interaction, and multi-zone/scene support (a21226, c023ee0, 2401f09)
- ✨ Add the **hypercolor CLI** with SilkCircuit-themed help, connection profiles, `hyper status` visual output, dynamic driver/device control commands, service management, completions, and TUI as a subcommand (8959a20, 75c61d8, 709deb5, 2b04338)
- ✨ Add the **Tauri desktop app** (`hypercolor-app`) with supervised daemon lifecycle, system tray with brightness presets and scene status, rolling file logging, first-run welcome overlay, pause on window hide, and native installers for Linux/macOS/Windows (7e39e5e, c28cfaa, 69e2628)
- ✨ Add **Windows platform support** with PawnIO SMBus transport and broker service, per-machine NSIS installer with hardware setup, Windows service mode, ANGLE GPU import, ACPI/NVML sensors, sleep/resume rediscovery, and elevated helper for SMBus repair (cbf226a, 65c685, 69e2628, 5310d86)
- ✨ Add the **Python client** (`hypercolor` on PyPI) with async/sync clients generated from OpenAPI, WebSocket protocol helpers, scene/zone surface with If-Match concurrency, and Home Assistant integration helpers (d2b7b06, 47a8b8d, 3007f1f)
- ✨ Add **audio reactive pipeline** with PulseAudio native capture, FFT spectrum analysis, beat detection, transient gating, motion-driven smoothing, and live input switching (0936bca, c2b2168, bf9ed0f)
- ✨ Add **Wayland screen capture** (PipeWire portal), live crop editor, ambilight edge-projection effect, and color tuning pipeline (d625b55, 0d1fdde, 85c9e31)
- ✨ Add **asset library** for user media with drag-and-drop upload, Lottie/WebP/video/stream URL support, and scene media admission caps (a8228d1, d1faf87, 4281b6f)
- ✨ Add **mDNS network discovery**, multi-server support, and per-device brightness control with direct-control locks (b3bcb43, 5ad58de)
- ✨ Add **session and power awareness** via systemd-logind, screensaver monitoring, configurable off-output behavior, and Windows sleep/resume (696b15e, e45f3d3, 4eed5e4)
- ✨ Add **MCP server** (Model Context Protocol) with tool handlers for effects, devices, scenes, displays, and structured output over HTTP (bde7c5e, b937e38, 6598a9b)
- ✨ Add **REST API** with OpenAPI spec generation, auth tiers, rate limiting, CORS, access log middleware, WebSocket binary frame channels, and JPEG preview endpoints (26fc6a5, 1458aaf, 59914f9)
- ✨ Add **CI/CD pipeline** with Rust/Servo/WASM/e2e lanes, Playwright harness, Criterion benchmarks, GitHub Actions release workflow with `.deb`/AUR/Homebrew/NSIS artifacts, and trusted npm publishing (adf39a9, a3b289d, 5cbc1b2)
- ✨ Add **documentation site** (Zola) with Luminary theme, 70+ spec documents, effect authoring guides, hardware compatibility database, and public roadmap (49ed277, b638191, 854ec5d)

### Changed

- 🔄 Switch color pipeline to **linear-light interpolation** with sRGB encode/decode, precomputed LUTs, and Oklch gradient blending (5ea5167, c688c37)
- 🔄 Raise default canvas to **640x480** with live FPS retune and adaptive SDK API (a0ecd22)
- 🔄 Replace the legacy `EffectEngine` with **scene-backed render groups** as the single rendering path (4cde65a, 9b8d221)
- 🔄 Migrate all HAL protocol encoders to **zerocopy typed structs** (Razer, Corsair, ASUS, PrismRGB, Blocks) for zero-copy frame encoding (9f61802, 98b556c, 2525f10)
- 🔄 Rename CLI binary to `hypercolor` and daemon to `hypercolor-daemon` (a7e25a5, 2b04338)
- 🔄 Rename SDK npm packages to `hypercolor` and `create-hypercolor` (ea73f10)

### Fixed

- 🐛 Preserve color saturation on RGBW WLED devices by sending RGB-only DDP frames (178a22c, 51e9c57)
- 🐛 Deduplicate devices by scanner fingerprint across rescans (1fdb0bf)
- 🐛 Cap reconnect retries and harden lifecycle wiring to prevent runaway loops (c08afef)
- 🐛 Fix memory leaks in Servo worker lifecycle, bound WS queues, and manage webview cleanup (585689, 701388f)
- 🐛 Stabilize frame pacing with admission-controlled cadence and paced outputs (ccd4321, 30780f0)
- 🐛 Fix reactive flickering in the web UI with Memo gates and signal identity fixes (13144c2)
- 🐛 Prevent canvas flicker from reactive DOM rebuilds (13ab279)
- 🐛 Preserve animation clocks across long uptime with monotonic daemon clocks (d3248d9, 84ffeb9)
- 🐛 Fix USB reconnect stalls and isolate USB device output actors (09b5466, 74392ab)
- 🐛 Harden WLED connection stability, protocol reliability, and endpoint metadata surfacing (1060ffb, 326109c)

### Security

- 🔒 Require auth for network daemon binds and make CORS config auth-bound (d02b4e5, 11f6aab)
- 🔒 Restrict credential file modes on disk (b05ae75)
- 🔒 Enforce media admission caps for MCP scene activation and validate broadcast targets (748e386, 71c051a)
- 🔒 Harden stream URL SSRF validation including IPv6/unspecified bypass (052a238, 804935f)
- 🔒 Validate WebSocket origin before upgrade and cap WS command body sizes (0a7b47b, 732cfe0)
- 🔒 Block cross-site loopback write requests and enforce control auth for preview writes (11423f1, 36372ef)
- 🔒 Bound animated media decode to prevent OOM (592867d, 18e983f)
- 🔒 Reject per-user PawnIO module directories for Windows services and secure service install paths (18df538, 4a8b24b, 9e4341a)
- 🔒 Pin CI actions to immutable commit SHAs (350d47a, b676e31)
- 🔒 Add unified network access modes with loopback-only defaults (ada10c9, e2812223)

### Removed

- 🔥 Remove OpenRGB direct backend in favor of the clean-room OpenRGB SDK bridge driver (0ecdee6, 4c36331)
- 🔥 Remove legacy `EffectEngine`, compatibility aliases, and stale migration paths (4cde65a, 91b0de1, 2c79e01)
- 🔥 Remove the standalone `hypercolor-desktop` crate, superseded by `hypercolor-app` (5af371a)
- 🔥 Remove the marketing website from the repository (83ac651)
- 🔥 Remove display overlay compositor, subsumed into display face composition blending (9c33e0d, 16e8222)

### Metrics

- Total Commits: 1,308
- Files Changed: 2,591
- Insertions: +720,254
- Deletions: -2,397

[0.6.3]: https://github.com/hyperb1iss/hypercolor/compare/v0.6.2...v0.6.3
[0.6.2]: https://github.com/hyperb1iss/hypercolor/compare/v0.6.1...v0.6.2
[0.6.1]: https://github.com/hyperb1iss/hypercolor/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/hyperb1iss/hypercolor/compare/v0.5.1...v0.6.0
[0.5.1]: https://github.com/hyperb1iss/hypercolor/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/hyperb1iss/hypercolor/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/hyperb1iss/hypercolor/compare/v0.3.2...v0.4.0
[0.3.2]: https://github.com/hyperb1iss/hypercolor/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/hyperb1iss/hypercolor/compare/v0.2.1...v0.3.1
[0.2.1]: https://github.com/hyperb1iss/hypercolor/releases/tag/v0.2.1
