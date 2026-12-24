<div align="center">

![OpenChroma: a glowing gradient ring logo next to the tagline 'One small RGB app for every light on your desk: Razer, ASUS ROG, Logitech, RGB memory and ARGB fans. Every feature free. No accounts. No telemetry.'](docs/presentation/hero.png)

[![CI](https://github.com/SenjuWoo/OpenChroma/actions/workflows/ci.yml/badge.svg)](https://github.com/SenjuWoo/OpenChroma/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/SenjuWoo/OpenChroma?label=release&color=40d6c1&labelColor=111520)](https://github.com/SenjuWoo/OpenChroma/releases/latest)
![Windows](https://img.shields.io/badge/Windows-10%20%7C%2011-897df1?labelColor=111520)
![Price](https://img.shields.io/badge/price-free%2C%20every%20feature-40d6c1?labelColor=111520)
[![Rust](https://img.shields.io/badge/rust-1.95%2B-f47e79?labelColor=111520)](Cargo.toml)
[![License: MIT](https://img.shields.io/badge/license-MIT-897df1?labelColor=111520)](LICENSE)

**[Download](https://github.com/SenjuWoo/OpenChroma/releases/latest)** · **[Why](#why-openchroma)** · **[Features](#what-you-get)** · **[Devices](#supported-devices)** · **[Privacy](#privacy)** · **[Changelog](CHANGELOG.md)**

</div>

OpenChroma runs every light on your desk from one place: Razer, ASUS ROG / Aura, Logitech, RGB memory, ARGB fans and strips, and any Windows Dynamic Lighting (LampArray) device. It replaces the lighting side of Razer Synapse, Armoury Crate, SignalRGB and G HUB with one 6 MB download that sits at about 0.1 % CPU.

## Why OpenChroma

| If this sounds familiar | OpenChroma |
|---|---|
| Synapse, Armoury Crate, G HUB and SignalRGB all running at once, each with its own services, updater and tray icon, and all fighting over the same lights | **One app for every brand.** The conflict finder shows which vendor apps are grabbing your devices and closes them with one click. |
| Armoury Crate is slow, buggy and heavy | **A 13 MB engine at about 0.1 % CPU.** Every device has its own thread, so one stuck device can't freeze the rest. |
| SignalRGB puts the good effects behind a subscription | **Every feature is free.** That covers the layered effect editor, gradients, per-device effects, screen and music sync, and the community library. |
| Lights flicker with low-fps windows, flashes or HDR highlights | **Flicker guard** notices choppy pictures, flashing and pulsing for each light and fades over them. HDR highlights count by their size, not their nits. Moving pictures stay quick. |
| Screen sampling locks up and only a reboot fixes it | **Screen and music capture run in their own small helpers.** If one hangs (driver reset, HDR or fullscreen switch), the engine replaces it within seconds. |
| Effects stop at the edge of each device | **One desk canvas.** Lay your devices out the way they sit on your desk, and a wave or a key ripple flows across all of them. |
| Accounts, telemetry, a cloud login just to change a colour | **No account, no telemetry, no update checks.** The engine contains no network code at all. |

![The OpenChroma studio: a desk canvas with speakers, a light strip, a keyboard, a mouse and a motherboard glowing in teal and purple Aurora, with the effect gallery on the right](docs/presentation/desk.png)

<p align="center">
  <img src="docs/presentation/gradient-ripples.webp" alt="Animation: Synthwave-gradient key ripples spreading across the keyboard, speakers, strips and mouse over a teal and purple Aurora" width="860"><br>
  <sub>Gradient key ripples on top of Aurora, playing across every device at once (demo mode)</sub>
</p>

## What you get

- **Effects:** Solid, Breathing, Wave, Spectrum, Aurora, Starlight, Ripple, Reactive keys, Music, Screen ambience and Off. Each has its own colours, brightness, speed and options.
- **Gradients for key presses and more.** Key glow, ripples, starlight, breathing and music can take their colours from a gradient:
  - **Build your own on a bar with markers.** Click to add a colour, drag to move it, right-click to remove it, up to 16 colours.
  - **Start from a preset or save your own.** Twelve ready-made gradients include Fire, Ocean, Synthwave and Equalizer, and you can save your own by name.
  - **Colour by.** Pick how each light takes its colour: changing as a press fades, random each press, across the desk, or from the centre out.
- **Your own effects.**
  - Stack up to 8 layers in the layer editor, each with its own blend mode.
  - Add up to 4 **On top** layers over any effect, such as key ripples over a rainbow or a soft key light under screen ambience.
  - Share an effect as a short code or a `.ocfx.json` file.
- **Fans and strips done right.**
  - Tell it what is on each ARGB header, and fans show as real rings, so effects sweep around them.
  - Per-header **colour order**, **power limit** and **colour balance** fix fans that show the wrong colour or turn yellow at full brightness.
- **Per-device control.** Every device can play its own effect, brightness or fixed colour, so the speakers can follow the screen while everything else runs Aurora. **Same colours as** keeps two devices in step.
- **Lives in the tray.** Close the window and the lights keep running. Profiles switch from the tray, from global shortcuts you record, or per app, for example a game profile that applies while the game is in front.
- **Automation.** Lights dim or go off when the screen sleeps, the PC locks or you've been idle a while (a playing video doesn't count as idle).

<table align="center"><tr>
<td align="center" width="50%"><img src="docs/presentation/gradients.png" alt="Gradient editor: a magenta-to-cyan bar with three markers, the middle one selected with its colour and position, next to the list of ready-made gradients from Fire to Candy" width="100%"><br><sub>The gradient bar and the ready-made gradients</sub></td>
<td align="center" width="50%"><img src="docs/presentation/device-settings-fans.png" alt="Three 24-LED fans drawn as rings on the desk in a Spectrum sweep, with the ARGB header panel showing fans, colour order and power limit" width="100%"><br><sub>Three fans on one ARGB header, with per-header colour fixes</sub></td>
</tr><tr>
<td align="center"><img src="docs/presentation/layer-editor.png" alt="Layer editor with an Aurora layer: draws, colour A and B, blend, opacity, follows and the device filter" width="100%"><br><sub>Layer editor: build an effect out of up to 8 layers</sub></td>
<td align="center"><img src="docs/presentation/conflicts.png" alt="Other lighting apps panel listing Logitech G HUB, Razer Synapse, ASUS Lighting Service and Windows Dynamic Lighting, each with a close button" width="100%"><br><sub>Conflict finder: closes vendor apps for this session, uninstalls nothing</sub></td>
</tr><tr>
<td align="center"><img src="docs/presentation/settings.png" alt="Settings panel: Start with Windows, tray icon, keep lighting on when the window closes, power saver, ASUS board lighting switch, and automation for display off, lock and idle" width="100%"><br><sub>Settings: start with Windows, power saver, automation, per-app profiles</sub></td>
<td align="center"><img src="docs/presentation/library.png" alt="Effect library with a paste-a-share-code box and saved effects Deep sea stars, Neon pulse and Sunset drift, each with Apply, Copy code and Export" width="100%"><br><sub>Effect library: share codes, files and the opt-in community tab</sub></td>
</tr></table>

## Get started

1. Download **`OpenChroma-Setup-<version>.exe`** from [Releases](https://github.com/SenjuWoo/OpenChroma/releases/latest) and run it.
2. Click **Install** and approve the Windows prompt once. OpenChroma goes to `C:\Program Files\OpenChroma`, shows up in Start and in **Settings > Apps**, and starts with Windows (untick that in the first window if you don't want it).
3. OpenChroma opens; the tray icon sits on the taskbar. Closing the window keeps your lights running.

Updating: run the newer setup; it replaces the installed version and keeps your settings. Removing: **Settings > Apps > OpenChroma > Uninstall**, or **Uninstall** in OpenChroma's Settings.

The setup isn't code-signed, so Windows SmartScreen may say it doesn't recognise it: **More info → Run anyway**. The SHA-256 of every file is in the release notes.

<details>
<summary>Portable copy (ZIP)</summary>

Unzip `OpenChroma-<version>-win64.zip` anywhere and run `OpenChroma.exe`. Settings stay in a `state` folder next to it. **Settings → Install OpenChroma** turns it into the installed app later and brings the settings along. Silent install for scripts: `OpenChroma-Setup-<version>.exe --quiet` (`--no-autostart`, `--no-launch`).
</details>

## Supported devices

Checked on real hardware:

| Device | Connection | Lights |
|---|---|---|
| ASUS ROG Strix Scope II NX keyboard | USB HID | 109 keys |
| ASUS Aura USB motherboard controller (AULA3) | USB HID | onboard LEDs + 3 ARGB headers, up to 120 LEDs each |
| Razer Basilisk V3 | USB HID | 11 zones |
| Logitech G560 speakers | USB HID (HID++ 2.0) | 4 zones |
| RGB memory with an ENE controller (ASUS Aura DRAM firmware, used by many brands) | SMBus through PawnIO, needs admin | per LED |
| Any HID LampArray device (Windows Dynamic Lighting) | USB / Bluetooth HID | per lamp |

**Experimental devices** are off by default (Settings → Devices). They are built from public protocol notes and have not been tried on real hardware. If one works or misbehaves for you, please open an issue. They cover:
- 45 Razer keyboards, mice and accessories;
- 4 more ASUS Aura USB boards;
- 6 Logitech HID++ devices.

<details>
<summary><b>RGB memory, graphics cards and what OpenChroma never writes</b></summary>

- **RGB memory** needs two things:
  - the free [PawnIO](https://pawnio.eu) driver (`winget install namazso.PawnIO`);
  - the engine running as administrator, which **Start with Windows** sets up.

  Only AMD chipsets (PIIX4 SMBus) are supported so far. OpenChroma only talks to known ENE controllers and never touches the memory's SPD, PMIC or temperature-sensor addresses.
- **Graphics card lighting** is not supported. There is no public protocol for those controllers, and guessed writes can change settings that persist or blank the display.
- **Every lighting command is volatile.** OpenChroma never writes to device flash or onboard profiles, so your hardware goes back to its own lighting whenever OpenChroma isn't running.
- **One exception, on ASUS boards only.** Armoury Crate can leave the board's "RGB LED" setting switched off, which keeps every board light dark for any app.
  - The engine switches it back on at start, using the same call Armoury Crate uses. That setting is stored in the board.
  - This hasn't been seen on test hardware yet: there the setting was already on.
  - OpenChroma never switches it off. **Settings → Turn ASUS board lighting back on** disables this.
- Each device family's protocol is written up in [`docs/protocols/`](docs/protocols/).

</details>

## Privacy

- **No telemetry, no accounts, no update checks.** The engine and the tray agent contain no network code, and the build gate checks this on every release.
- **Typing.** Key presses are read only while an effect that uses them is showing. Only "a key at this position was pressed" reaches the engine; which key it was is never saved or logged.
- **Music.** Audio is turned into a few levels in memory. It is never recorded or saved.
- **Per-app looks** compare the program in front with your rules. Its name isn't logged or saved anywhere.
- **Community library: off by default.** When you turn it on, the studio sends plain HTTPS GET requests for the library index and for the effects you choose to download. They carry no cookies and no identifiers. Each download is checked against the SHA-256 in the index. **Submit** opens your own browser; the app itself uploads nothing. Shared effects are CC0.

## Lighter than what it replaces

Measured with `scripts/measure.ps1` on version 0.6.0, using the release build with the studio window closed:

| Process | CPU (whole PC) | RAM (working set) |
|---|---|---|
| `openchroma-engine`, Wave at 60 Hz | 0.11 % | 13 MB |
| `openchroma-engine`, Screen sync | under 0.1 %, ~0 % over a still picture | 13 MB |
| screen helper (runs only while an effect uses it) | under 0.1 % | 38 MB |
| music helper (runs only while an effect uses it) | 0.03 % | 12 MB |
| `openchroma-agent` (tray) | ~0 % | 11 MB |

A static scene, or Screen sync over a picture that stands still, sends only a 2-second keep-alive. **Power saver** (off by default) caps animation at 30 Hz and memory lighting at 15 Hz. Closing the studio window frees all of its memory while the lights keep running.

## How it works

```mermaid
flowchart LR
  STUDIO["Studio window"] -->|settings| ENGINE
  AGENT["Tray agent<br/>shortcuts, automation"] -->|keys, profiles| ENGINE
  ENGINE["Engine<br/>one thread per device"] --> HID["Razer, ASUS, Logitech,<br/>LampArray over HID"]
  ENGINE --> SMB["RGB memory<br/>over SMBus"]
  ENGINE -.->|only while needed| HELP["Screen and<br/>music helpers"]
```

Unplugging, plugging in, sleep and resume are handled by the engine. Effects are stacks of declarative layers rendered per LED; the file format is in [docs/effect-format.md](docs/effect-format.md) and the design decisions are in [docs/DECISIONS.md](docs/DECISIONS.md).

<details>
<summary><b>Retiring the vendor apps for good</b></summary>

OpenChroma closes vendor apps for the current session when you ask. For a vendor lighting **service** (ASUS LightingService, Razer Chroma SDK, SignalRGB), the conflict panel also has **Turn off permanently**, and **Restore** puts it back the way it was. Nothing is uninstalled.

- **Logitech G HUB:** turn off *Start on login* in G HUB's settings, or uninstall it if you don't need its macros or DPI profiles.
- **Razer Synapse:** in Task Manager → Startup apps, disable *Razer Synapse* and *Razer Central*. Mouse DPI stages stored on the mouse keep working.
- **SignalRGB:** turn off *Launch on startup*, or uninstall it.
- **Armoury Crate:** keep it if you use it for fans, power or updates. To stop only its lighting, use **Turn off permanently** on *ASUS Aura lighting*. Don't touch *ArmouryCrateService*.
- **Windows Dynamic Lighting:** Settings → Personalization → Dynamic Lighting, turn off *Use Dynamic Lighting on my devices*.

</details>

<details>
<summary><b>Engine command line</b></summary>

```
openchroma-engine --probe            list devices and displays, change nothing
openchroma-engine --effect wave      start with a given effect
openchroma-engine --status           print the running engine's status (JSON)
openchroma-engine --stop             stop a running engine
```

</details>

## Build from source

Needs Rust 1.95 or newer (2024 edition) on Windows x64.

```
cargo build --release --workspace
pwsh -File scripts/verify.ps1          # fmt, clippy, tests, no-network check, release build
pwsh -File scripts/measure.ps1 -Effect wave -Seconds 60
pwsh -File scripts/package.ps1         # release ZIP and SHA-256
```

Crates:
- `core`: scene model, effects, IPC and settings.
- `engine`: device protocols, runtime, and the screen and audio helpers.
- `agent`: tray icon and automation.
- `studio`: the egui interface and the community client.

## License

[MIT](LICENSE). The PawnIO SMBus module embedded for memory lighting is LGPL-2.1; its licence and source note are in [`vendor/pawnio-modules/`](vendor/pawnio-modules/). Razer, ASUS, ROG, Aura, Logitech, Armoury Crate, Synapse, G HUB and SignalRGB are trademarks of their owners; OpenChroma is unofficial and not affiliated with any of them.
