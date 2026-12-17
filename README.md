# OpenChroma

One small, fast lighting app for Windows. It covers Razer, ASUS ROG / Aura, Logitech, RGB memory, ARGB fans and strips, and any HID LampArray device, and replaces the lighting parts of Razer Synapse, Armoury Crate, SignalRGB and G HUB.

- Every feature is free.
- There are no accounts and no telemetry.
- It makes no network connections unless you turn on the community library yourself.

![OpenChroma studio](docs/screenshots/overview.png)

## What you get

- **One desk canvas.** Every light you own sits on one 2D canvas. Drag devices to where they sit on your desk, scroll to resize, and press R to rotate. Effects flow across the whole desk, not device by device.
- **Effects:**
  - Solid, Breathing, Wave, Spectrum and Aurora.
  - Starlight: stars twinkle on and off.
  - Ripple: rings spread from each key you press.
  - Reactive keys: pressed keys glow and fade.
  - Music: lights react to whatever your PC is playing.
  - Screen ambience and Off.

  Each effect has its own colours, brightness, speed and options. For example, ripple and reactive can take a new colour on every press, or a gradient.
- **Gradients for key presses and more.** Key glow, ripples, starlight, breathing and music can take their colours from a gradient instead of one colour: a press can change colour as it fades, each press can pick a random colour from it, or the colour can follow where the key sits. Build your own on a bar with markers (click to add a colour, drag to move, right-click to remove, up to 16), start from 12 ready-made ones such as Fire, Ocean, Synthwave or Equalizer, and save your own by name.
- **Make your own effects.** The layer editor stacks up to 8 layers.
  - Each layer has a source: solid, gradient, wave, spectrum, aurora, starlight, ripple, key glow, music or screen.
  - Each layer has a blend: normal, add, lighten, multiply or screen.
  - Effects save to your library and export as `.ocfx.json` files. A short share code lets anyone paste an effect in.
  - The format is documented in [docs/effect-format.md](docs/effect-format.md).
- **On top layers.** Stack up to 4 layers over any effect: key ripples on a rainbow, starlight on aurora, rainbow key presses on music, or a soft key light so you can still see your keys under screen ambience. They keep playing when you switch effects. Each layer has the full editor controls, and **Make it one custom effect** turns a combo into an effect you can save and share.
- **Mix effects per device.** Any device can play its own effect with its own colours: speakers on screen ambience, everything else on aurora, keyboard ripples on top of both.
- **Community library (opt-in, off by default).** Browse and download effects other people shared, or submit your own. Shared effects are CC0. See [What the community library sends](#what-the-community-library-sends).
- **Fans and strips.** For each ARGB header, tell OpenChroma what is plugged in, in chain order.
  - Presets cover fans with 8, 9, 12, 16, 18, 20, 24 or 34 LEDs and strips with 10 to 60 LEDs. Any other LED count can be typed in.
  - Fans show as real rings on the desk, so effects sweep around them.
  - A header you never set up still drives 60 LEDs, so connected fans light up straight away.
  - Per header fixes for fans that show the wrong colours:
    - **Colour order:** for fans that read red, green and blue in another order (blue shows as green, for example).
    - **Power limit:** for a long chain of fans that sags at full brightness, so light colours turn green or yellow. It dims the header only when a colour would draw too much.
    - **Colour balance:** for fans that tint differently from your others.
  - **Same colours as:** a header can show exactly the colours of another light, such as the board logo.
- **Per-device control.** Turn a device on or off, give it its own brightness, a fixed colour or its own effect, and set the length of each header. **Colour balance** corrects LEDs that look too green or too pink, and **Same colours as** keeps two devices, such as two memory sticks, in step.
- **Profiles.** Save, rename and switch looks from the top bar or the tray menu.
- **Tray icon.** Closing the window keeps your lights running. From the tray you can switch profiles, pause automation, start the engine or quit everything.
- **Automation.**
  - Dim or turn off the lights when the screen sleeps, the PC locks, or after an idle time.
  - Per-app looks, such as a profile that applies while a game is in front.
  - Global shortcuts that you record yourself (they need Ctrl or Alt).
- **Power saver** for slower PCs. It caps animation at 30 Hz and memory lighting at 15 Hz. Off by default.
- **Conflict finder.** It shows which vendor apps are fighting over your lights and closes them for this session when you click. A vendor lighting service can also be turned off permanently, with a Restore button. Nothing is uninstalled.

## Supported devices

These have been checked on real hardware:

| Device | Connection | Lights |
|---|---|---|
| ASUS ROG Strix Scope II NX keyboard | USB HID | 109 keys |
| ASUS Aura USB controller (motherboard, AULA3) | USB HID | onboard LEDs + 3 ARGB headers (fans and strips, up to 120 LEDs each) |
| Razer Basilisk V3 | USB HID | 11 zones |
| Logitech G560 speakers | USB HID (HID++ 2.0) | 4 zones |
| RGB memory with an ENE controller (ASUS Aura DRAM firmware, used by many brands) | SMBus through PawnIO, needs admin | per LED |
| Any HID LampArray device (the Windows Dynamic Lighting standard) | USB / Bluetooth HID | per lamp |

**Experimental devices** are off by default. Turn them on in Settings → Devices. They were built from public protocol notes and have not been tried on real hardware. If one works or misbehaves for you, please open an issue.
- 45 Razer keyboards, mice and accessories that use the extended-matrix protocol.
- 4 more ASUS Aura USB mainboard controllers.
- 6 Logitech HID++ devices with the 0x8070 colour feature.

Memory lighting needs two things:
- the free [PawnIO](https://pawnio.eu) driver (`winget install namazso.PawnIO`);
- the engine running as administrator, which **Start with Windows** sets up.

Only AMD chipsets (PIIX4 SMBus) are supported so far. OpenChroma only talks to known ENE controllers. It never touches the memory's SPD, PMIC or temperature sensor addresses.

Graphics card lighting is not supported. There is no public protocol for those controllers, and guessed writes can change settings that persist or blank the display.

Every lighting command is volatile. OpenChroma never writes to device flash or onboard profiles, so your hardware goes back to its own default lighting whenever OpenChroma isn't running. One exception, on ASUS boards only: Armoury Crate can leave the board's "RGB LED" setting switched off, which keeps every board light dark for any app. The engine switches it back on at start, with the same call Armoury Crate uses when it applies an effect (not yet seen doing so on test hardware). That setting is stored in the board. OpenChroma never switches it off, and **Settings → Turn ASUS board lighting back on** disables this. Each family's protocol is written up in `docs/protocols/`.

## Privacy

- **No telemetry, no accounts, no update checks.** The engine and the tray agent contain no network code. The build gate checks this on every release.
- **Typing.** Key presses are read only while an effect that uses them is showing (ripple, reactive keys). Only "a key at this position was pressed" reaches the engine. Which key you pressed is never saved or logged.
- **Music.** Audio is analysed in memory into a few levels. It is never recorded or saved.
- **Per-app looks.** These compare the name of the program in front with your rules. The name is not logged or saved anywhere else.

### What the community library sends

The library is off until you turn it on in Settings → Community. While it is on, the studio sends two kinds of request:
- HTTPS GET requests for the library index;
- HTTPS GET requests for the effect files you choose to download.

They go to the address shown in Settings, which by default is a public GitHub repository. They carry no cookies, credentials or identifiers, though the host sees your IP address as with any web request. Each download is checked against the size and SHA-256 listed in the index before it is saved.

"Submit" opens your own browser on the library's submit page with the share code filled in. The app itself uploads nothing.

## How it is built

- **`openchroma-engine.exe`** is a headless engine that drives the devices.
  - Each device has its own thread, so a stuck device can't freeze the others.
  - Animated effects run at up to 60 Hz. Static scenes only send a 2-second keep-alive.
  - Unplugging, plugging in, sleep and resume are all handled automatically.
- **`openchroma-agent.exe`** is the tray icon. It handles shortcuts, automation and key presses for key effects. It runs as a normal user with about 2 MB of private memory.
- **Helpers.** Screen sampling and music analysis each run in their own small process, and only while an effect needs them. If one hangs (driver reset, HDR or fullscreen switch), the engine replaces it within seconds.
- **`OpenChroma.exe`** is the studio window. Closing it frees all of its memory while the lights keep running.

Measured on an 8-core desktop with a release build and the studio closed. CPU is a share of the whole machine, as Task Manager shows it.

| Effect | Engine CPU | Engine RAM | Notes |
|---|---|---|---|
| Solid | ~0 % | ~10 MB | |
| Wave (60 Hz) | 0.06 % | ~10 MB | |
| Screen ambience (60 fps) | 0.03 % | ~10 MB | capture helper 0.01 % CPU |
| Aurora with 2 RGB memory sticks | 0.6 % | ~11 MB | memory lighting sits on a slow bus |
| Starlight with 2 RGB memory sticks | 1.0 % | ~11 MB | power saver lowers this |

## Install and run

1. Unzip `OpenChroma-0.3.0-win64.zip` anywhere you like, for example `C:\Apps\OpenChroma`.
2. Run `OpenChroma.exe`. It starts the engine and the tray icon for you.
3. Optional: **Settings → Start with Windows** starts the engine and the tray icon when you sign in. The engine runs with administrator rights (Windows asks once), which memory lighting needs.

Settings are kept in a `state` folder next to the program when that folder is writable, otherwise in `%LOCALAPPDATA%\OpenChroma`.

With Start with Windows on, the engine runs as administrator. Put OpenChroma in a folder that only administrators can change, such as `C:\Program Files\OpenChroma`, so that no other program can swap the engine file.

Engine command line (for scripts):

```
openchroma-engine --probe            list devices and displays, change nothing
openchroma-engine --effect wave      start with a given effect
openchroma-engine --status           print the running engine's status (JSON)
openchroma-engine --stop             stop a running engine
```

## Replacing the vendor apps for good

OpenChroma closes vendor apps for the current session when you ask it to.

For a vendor lighting *service* (ASUS LightingService, Razer Chroma SDK, SignalRGB), the conflict panel also has **Turn off permanently**, and **Restore** puts the service back the way it was.

For the apps themselves:

- **Logitech G HUB:** in G HUB's settings, turn off *Start on login*. You can also uninstall G HUB if you don't need its macros or DPI profiles.
- **Razer Synapse:** in Task Manager → Startup apps, disable *Razer Synapse* and *Razer Central*. Mouse DPI stages stored on the mouse keep working.
- **SignalRGB:** turn off *Launch on startup* in its settings, or uninstall it.
- **Armoury Crate:** keep it if you use it for fans, power or updates. To stop only its lighting, use **Turn off permanently** on *ASUS Aura lighting* in the conflict panel. Don't touch *ArmouryCrateService*.
- **Windows Dynamic Lighting:** in Settings → Personalization → Dynamic Lighting, turn off *Use Dynamic Lighting on my devices* so that Windows doesn't fight over your devices.

## Build from source

Requires Rust 1.88 or newer (2024 edition) on Windows x64.

```
cargo build --release --workspace
pwsh -File scripts/verify.ps1          # fmt, clippy, tests, no-network check, release build
pwsh -File scripts/measure.ps1 -Effect wave -Seconds 60
pwsh -File scripts/package.ps1         # ZIP and SHA-256
```

The workspace has four crates:
- `core`: scene model, effects, IPC and settings.
- `engine`: device protocols, runtime, and the screen and audio helpers.
- `agent`: the tray icon and automation.
- `studio`: the egui interface and the community client.

## Licence

MIT. The PawnIO SMBus module embedded for memory lighting is LGPL-2.1; its licence and source note are in `vendor/pawnio-modules/`.
