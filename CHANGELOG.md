# Changelog

## 0.7.1 - 2026-12-24

### Fixed
- **HDR highlights no longer make the lights flicker.** On an HDR desktop a few very bright pixels could light up a whole screen area, so sparkles, reflections and dynamic HDR made every light jump. Each pixel now counts by its size on the screen, never by more than full brightness.
- **HDR colours match the screen.** OpenChroma assumed a fixed white level; it now uses the "SDR content brightness" you set in Windows. Lights on an HDR desktop get darker and more accurate, because bright spots no longer outshine their surroundings.
- **Fast colour changes no longer flash.** With the Flicker guard on, a hard cut is now a quick fade of about 0.3 seconds. Ordinary movement stays as quick as your Smoothing setting makes it; only very fast pans trail a little.
- **Quick pulsing is smoothed too.** The Flicker guard only noticed hard steps; now it also sees fluent pulsing, repeated flashes and fine shimmer. Slow swells keep their range. Big ones close to two a second can lose up to about a third when the frame rate is low or uneven.

## 0.7.0 - 2026-12-24

### Fixed
- **Screen sync no longer flickers with low-fps windows.** Lights used to jump with every picture of a choppy window, video or game, worst on speakers, which take only about 14 colours a second. The new **Flicker guard** notices low frame rates and repeated flashing for each light and fades over them. In a side-by-side run with a 10 fps window, the speakers' jumps between two updates fell from 47 levels to 2 at most.
- Dark colours between two brightness levels no longer blink.
- Slow devices take every captured picture into account instead of whichever one was there when they were ready.
- On-top layers now also show on speaker lights that have their own screen area.

### Added
- **Flicker guard** switch under the Screen effect's Smoothing slider, on by default. Fluent pictures stay as quick as your Smoothing setting makes them, and so does a single change such as switching windows.
- Smoothing, Flicker guard and Display also show when only one device, a custom effect or an on-top layer uses the screen colours.

### Changed
- ASUS boards and Logitech G560 speakers are sent only the headers and zones whose colours changed. A board with some still headers now refreshes the moving ones up to twice as often.
- The studio's preview fades between the engine's pictures instead of stepping ten times a second.
- Updated the image and error-handling libraries the studio is built with.
- Smoothing applies to the screen colours only, so key ripples and starlight on top of them stay crisp.

## 0.6.0 - 2026-12-22

### Fixed
- **Memory lighting dropped out** when a monitoring tool used the same bus. OpenChroma now waits its turn and carries on instead of closing the memory, and it repaints the memory by itself when another program changed its colours.
- **Memory missing after sign-in** until the next restart when the bus was busy or its driver was still starting. OpenChroma keeps looking.
- **Colour and brightness corrections were lost when switching profiles.** Component choices, colour order, balance and power limits describe your hardware, so every profile now shares them. Profiles still keep their own effect, colours and layout. Corrections made in one profile are copied to the others the first time you open 0.6.0.
- A device that did not answer properly at start stayed off until you plugged it in again. It is now asked again from time to time.
- Lights no longer go off or dim as idle while a video plays.
- After locking the PC with Win+L, the first press of a key that was held at that moment was ignored by key effects.
- A shortcut another program was using at sign-in is tried again later instead of staying dead.
- `openchroma-engine --status` works without the studio open.

### Changed
- **Screen sync rests with the picture.** While nothing moves on the screen, the engine uses over 90 % fewer CPU cycles than 0.5.0 (measured side by side). With a video or game running it costs the same as before.
- **Lighter studio.** Drawing an animated desk takes about half the CPU it did. While another window is in front it draws 30 frames a second instead of 60.
- Lighting starts without waiting for the ASUS motherboard service.
- The log no longer repeats the same device error over and over.
- Release files no longer contain folder names of the PC that built them.
- Built with eframe 0.38; building from source needs Rust 1.95 or newer.

## 0.5.0 - 2026-12-18

### Added
- **Installer.** `OpenChroma-Setup-<version>.exe` installs OpenChroma like any other Windows app: into `C:\Program Files\OpenChroma`, with a **Start** entry (Windows Search finds it), an entry in **Settings > Apps** with an uninstaller, and **Start OpenChroma when I sign in** ticked by default. Windows asks for administrator approval once. Running it again updates in place. Silent install: `--quiet`.
- **Your settings come along.** The installer copies the settings of the copy you used before (a ZIP folder or an older install) to `%LOCALAPPDATA%\OpenChroma`.
- **Install from a ZIP copy.** Settings shows **Install OpenChroma** in a copy that runs from its own folder, and **Uninstall** in the installed one.
- **Uninstaller.** Removes the program, its Start and Apps entries, the sign-in task and the tray's sign-in entry, and turns back on any vendor lighting service OpenChroma turned off. Your lighting settings stay unless you tick **Also delete my lighting settings**.
- The tray icon shows on the taskbar right after installing instead of in the hidden icons menu (until you move it yourself).
- App icon and version details on every OpenChroma program: Task Manager shows **OpenChroma**, **OpenChroma lighting engine** and **OpenChroma tray** instead of file names.

### Fixed
- **No tray icon after a restart** when Start with Windows had been turned on in 0.2 or earlier: only the engine started at sign-in. OpenChroma now repairs the sign-in entries the next time it opens, and the installer sets them up from scratch.

### Changed
- A copy in Program Files keeps its settings in `%LOCALAPPDATA%\OpenChroma`, also when a part of it runs with administrator rights.
- `scripts/package.ps1` builds the installer next to the portable ZIP and removes older versions' files from `dist`.

## 0.4.0 - 2026-12-17

### Added
- **Gradients for key presses and more.** Key glow, key ripples, starlight, breathing and music layers have a **Colours** choice: Single, Rainbow (key glow and ripples) or **Gradient**. With a gradient, **Colour by** picks how each light takes its colour:
  - Key glow: changes as it fades, random each press, across the desk, or centre to edge.
  - Ripples: changes as it spreads, random each ring, across the desk, or across the ring.
  - Starlight: changes as it twinkles, random each star, across the desk, or from the middle.
  - Breathing: the next colour each breath, random each breath, across the desk, or from the middle.
  - Music: by loudness (green to red bars, for example), along the bars, random per light, or from the middle.
- **Gradient editor**: a colour bar with markers. Click the bar to add a colour, drag a marker to move it, right-click a marker to remove it, and pick one to set its colour (Primary, Accent or any fixed colour) or position. **Reverse** and **Spread evenly** tidy it up. Every gradient in the app uses it, the Gradient and Clouds layers included.
- **Ready-made gradients**: Your colours, Fire, Ocean, Sunset, Synthwave, Neon, Ice, Toxic, Lava, Forest, Candy, Equalizer and Rainbow.
- **Saved gradients**: **Save…** keeps a gradient by name; it shows under **Gradients…** everywhere, in every profile.
- The colour controls also sit right under the Reactive keys, Ripple, Starlight, Breathing and Music effects, so you don't need the layer editor for them.
- On-top presets **Gradient keys** and **Gradient ripples**.

### Changed
- Gradients hold up to 16 colours (was 8).
- Effect files that use a gradient fill or more than 8 colours are saved as format version 2. Every other effect is still saved as version 1 and opens in OpenChroma 0.3; OpenChroma 0.3 tells you a version 2 file needs a newer OpenChroma. Going back to 0.3 after using a gradient in your settings makes 0.3 set the settings file aside and start with defaults.

## 0.3.2 - 2026-12-17

### Added
- **Effect on this device**: any device can play its own effect with its own colours and speed, for example speakers on screen ambience while everything else plays aurora. A switch keeps the on-top layers (key ripples, a soft key light) over it. Off still turns everything off.
- **Soft key light** on-top preset: a faint white light on the keyboard only, so keys stay readable under dark effects such as screen ambience.
- **Same colours as** per device: a device can show exactly the same colours as another one, so side-by-side memory sticks or fans change together instead of one trailing the other in a wave.
- **Same colours as** per fan or strip header: in the device panel under Fans and strips, any header can show the colours of another light, such as the board logo or a memory stick. Its LEDs are drawn inside that light's spot, so fans match the logo instead of showing a slice of a wide gradient.
- **Colour order** per fan or strip header (RGB, GRB, RBG, BRG, BGR, GBR): fans that show the wrong colours, such as green or orange instead of blue and purple, read their colour bytes in another order. Pick the order that matches the rest. 12 V RGB headers get the same setting in their own section.
- **Power limit** and **colour balance** per fan or strip header. A long chain of fans on one header can sag at full brightness: blue fades first, so mixed colours such as light blue turn green or yellow. The power limit dims that header only when a colour would draw too much. Single colours stay at full brightness. The header's colour balance matches fans that tint differently from the others.
- **Colour balance** per device: red, green and blue sliders in the device panel, for LEDs that show colours differently from the rest (memory that looks too green or too pink).

### Changed
- Memory colour correction is gentler, so mixed colours no longer overshoot (turquoise drifting to green, purple to pink).

### Fixed
- With the main effect set to Off, a device's own effect (for example screen ambience) no longer keeps screen capture or audio running.
- **Same colours as** works straight away: before, a device only matched its leader after the leader had been moved on the desk, and not at all when their parts had different names.
- **ASUS motherboard lights stayed dark** (board logo, fans, AIO pump on the ARGB and 12 V headers) after Armoury Crate had saved a dark profile. Armoury Crate switches the board's "RGB LED" power setting off then, and that blocks every program. The engine now turns that setting back on at start when it is off, with the same call Armoury Crate uses (not yet seen switching it on by itself on test hardware). It never turns it off. This is the one setting OpenChroma stores in hardware; **Settings → Turn ASUS board lighting back on** disables it.
- A quick tap on a slider now sets it (before, only a press held over a frame or a drag did).
- The device panel's footer no longer draws the device details over the Reset position button.
- If the settings file is locked by another program when the studio opens, the studio no longer replaces your lights with the default look. It keeps trying, switches to your settings when the file opens, and saves again.

## 0.3.1 - 2026-12-16

### Added
- **On top** layers: up to 4 layers that play over any effect and stay when you switch effects. You can stack key ripples, key glow, rainbow keys, starlight, a music pulse or a breathing glow on any effect, including your own.
  - One-click presets.
  - Every layer has the full layer-editor controls: source, colours, blend, opacity, what it follows (music or typing) and which device kinds it lights.
  - **Make it one custom effect** folds the effect and its on-top layers into one effect, which you can save to your library and share.
  - On-top layers are saved per profile. Off still turns every light off.

### Fixed
- ROG Strix B850-F: fans stayed dark.
  - OpenChroma now sends the board's Gen 1 mode packet before direct mode, so fans on the ARGB headers take colour. The packet is volatile; nothing is saved to the board.
  - The two 12 V RGB header LEDs are now driven too, so 4-pin RGB fans light.

## 0.3.0 - 2026-12-16

### Added
- Tray icon (`openchroma-agent.exe`, normal user, about 2 MB private memory). Closing the studio keeps the lights running. The tray menu opens the studio, switches profiles, pauses automation, starts the engine and quits everything.
- Automation:
  - dim or turn off the lights when the display sleeps, the PC locks, or after an idle time;
  - per-app looks while a given program is in front;
  - recorded global shortcuts.
- New effects:
  - Starlight;
  - Ripple, with rings from each key press;
  - Reactive keys, where pressed keys glow and fade;
  - Music, which follows what the PC plays (WASAPI loopback in its own helper process).
- Ripple and reactive can take a new colour on every press.
- Layer editor: up to 8 layers, each with a source (solid, gradient, wave, spectrum, aurora, starlight, ripple, key glow, music, screen) and a blend mode.
- Effect library: save and load effects, export and import `.ocfx.json` files, and copy or paste share codes.
- Community library, opt-in and off by default. You can browse an index over HTTPS, download effects (size and SHA-256 are checked before saving) and submit through your browser. Shared effects are CC0.
- Fans and strips on ARGB headers. You add fans and strips in chain order, from presets or with any LED count. Fans show as rings on the desk. A header that was never set up now drives 60 LEDs, so connected fans light without any setup.
- A generic HID LampArray driver, so any device built for Windows Dynamic Lighting works.
- Experimental devices, off by default: 45 Razer extended-matrix models, 4 ASUS Aura USB mainboards and 6 Logitech HID++ 0x8070 devices. All of them use volatile commands only.
- Power saver: animation at 30 Hz, memory lighting at 15 Hz.
- Settings sections: General, Automation, Shortcuts, Devices, Community and Help. Help has copy diagnostics (no paths) and restore defaults, which keeps a backup.
- A first-run welcome card.
- The studio desk shows live key presses. Gallery previews of key effects use simulated typing.

### Changed
- Memory lighting holds very small colour steps for up to 200 ms per block. On slow effects this roughly halves SMBus time with no visible change.
- Settings schema 3. The schema 2 file is kept next to it as `settings.v2.json`.
- The build gate now checks that the engine and the agent contain no network code and load no network libraries.

## 0.2.0 - 2026-12-16

### Added
- RGB memory lighting for ENE DRAM controllers (ASUS Aura DRAM firmware) over SMBus through the PawnIO driver, per LED. Volatile direct mode only. SPD, PMIC and sensor addresses are refused by the bus layer.
- Memory colour shaping: the brightest channel keeps its level and the others are deepened, so mixed colours no longer wash out to white on memory.
- Long block writes after a read-back check, plus change detection, keep memory lighting to about 1 % CPU at 25 Hz.
- Start with Windows now registers an "OpenChroma Engine" scheduled task that runs the engine with administrator rights (one UAC prompt). This is needed for memory lighting. The studio starts the engine through it.
- Conflict panel: **Turn off permanently** for vendor lighting services, with **Restore** back to the recorded start type.
- The engine reports the memory bus in `--probe` and in its log, and shows a status warning when memory lighting is off for lack of admin rights.

### Changed
- Shared-memory, event and mutex objects carry an explicit security descriptor, so an elevated engine and a normal studio can talk to each other.

### Not supported
- GPU lighting (the test machine's NVIDIA card): no known controller was found on its I2C buses, and nothing is written there.

## 0.1.0 - 2026-12-16

First release.

### Added
- Headless engine (`openchroma-engine.exe`). Each device runs on its own thread with a shared effect clock, and animated effects go up to 60 Hz. Static scenes only send a 2 s keep-alive.
- Direct USB HID drivers for:
  - ASUS ROG Strix Scope II NX: per key.
  - ASUS Aura USB motherboard controller: onboard LEDs plus 3 ARGB headers, strip length set by the user.
  - Razer Basilisk V3: per zone.
  - Logitech G560: 4 zones, HID++ 2.0.
  - All commands are volatile; nothing is written to device flash.
- Effects: Solid, Breathing, Wave, Spectrum, Aurora, Screen ambience and Off, with primary and accent colours, brightness and speed.
- Screen ambience runs in a separate capture helper process (DXGI Desktop Duplication). The helper has a heartbeat watchdog: a killed helper is replaced in about 1 s and a frozen one in about 5 s. A recovery state machine (unit-tested) handles display resets, the lock screen and resolution changes without a restart. The kill and freeze cases were also checked live.
- Hot-plug and sleep/resume handling: devices come back by themselves. Busy devices retry with backoff.
- Studio (`OpenChroma.exe`), with:
  - a live desk canvas: drag, resize and rotate devices, with snapping guides;
  - an effect gallery with live previews;
  - per-device brightness, colour override and enable switch;
  - ARGB strip lengths and per-device screen areas;
  - profiles;
  - a conflict finder that closes vendor lighting apps for this session only, when you click;
  - Start with Windows (engine only);
  - troubleshooting actions (rescan, re-initialise, stop engine).
- Shared-memory IPC between studio and engine. Closing the studio frees all UI memory while the lights keep running.
- `scripts/verify.ps1` (fmt, clippy, tests, release build) and `scripts/measure.ps1` (CPU and RAM).

### Measured
- Engine: about 10 MB working set, 2 MB private memory. CPU (share of the whole machine): 0.06 % on Wave, 0.03 % on Screen ambience at 60 fps.
- Capture helper: 0.01 % CPU, 38 MB (mostly graphics driver memory). It runs only while Screen ambience is on.
