# OpenChroma decisions

ADR-style record. One entry per decision: status, decision, why, consequence.
Dated 2026-12-16. Applies to v0.1.0 unless stated. "Verified" means checked against the
cited primary source or the file named; "hypothesis" means it must be confirmed in the
live bring-up package before anyone builds on it.

---

## ADR-001 LampArray is not used by the engine in v0.1.0; all four USB devices go HID-direct

Status: accepted.

Decision: The headless engine does not use `Windows.Devices.Lights.LampArray`. `engine/src/lamp.rs`
is kept but compiled only under a cargo feature `lamparray` (off by default), and the WinRT
`windows` features it needs leave the default build. The G560 is driven over HID (MI_02,
page 0xFF43, usage 0x0202).

Why (verified, learn.microsoft.com "Dynamic lighting", Packaging and app identity):
background ("ambient") control "is enforced by the AmbientLightingServer, which only accepts
connections from an AmbientLightingClient in a process with package identity (packaged app)
supporting the extension" `com.microsoft.windows.lighting`. An unpackaged process only gets a
device while it is the foreground app. A windowless engine is never foreground, so
`IsAvailable` stays false. Getting identity means MSIX or a signed sparse package plus a
side-by-side manifest, which conflicts with a portable ZIP and needs a trusted certificate.

The G560 node `USB\VID_046D&PID_0A78&LAMPARRAY` is not a usbccgp child (those are `&MI_xx`).
Hypothesis: it is a software node created by G HUB and is inert once G HUB is closed. Either
way it cannot be the engine's route.

Consequence: no WinRT/combase in the engine (less RAM). Generic Dynamic Lighting devices are a
later phase and need their own ADR (sparse package + AppExtension).

Source: https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/lighting-dynamic-lamparray

## ADR-002 Windows Dynamic Lighting is asked to stand down by the user, not by registry writes

Status: accepted.

Decision: OpenChroma never writes Dynamic Lighting registry values (undocumented). The Conflicts
panel shows a "Windows Dynamic Lighting" row whenever any present device exposes a HID Lighting
and Illumination collection (usage page 0x59, visible through the normal hidapi enumeration) and
offers one button that opens `ms-settings:personalization-lighting` (documented URI) with the
instruction to switch off "Use Dynamic Lighting on my devices" for devices OpenChroma drives.

Why (verified, same page): with the toggle off "devices should function with their default
non-Dynamic Lighting behavior"; a device not selected for background control "operates in
Autonomous mode". No documented API or policy lets a third-party app flip it.

## ADR-003 Screen sampling stays on DXGI Desktop Duplication, in a separate helper process

Status: accepted. Replaces "capture thread inside the engine".

Decision:
1. Capture API: DXGI Desktop Duplication. Windows.Graphics.Capture is rejected for v0.1.0.
2. Capture runs in a child process: the same executable started as
   `openchroma-engine.exe --capture <display>`, alive only while effect == Screen, lighting is
   enabled and at least one device is active. It exits 5 s after Screen is deselected.
3. The helper publishes the 32x18 grid plus a heartbeat (sequence, tick, state, reset count)
   through a shared-memory channel. The engine reads it; it never calls D3D or DXGI itself
   (display names for the UI are also listed by a short-lived helper run or by the Studio).
4. Watchdog: the helper recreates its duplication and D3D device on any error with backoff
   100 ms to 2 s, forever. The engine kills and respawns the helper if the heartbeat is older
   than 3 s (respawn backoff 1 s to 30 s). The helper sits in a kill-on-close job object so it
   cannot outlive the engine. Stale grid for more than 1 s means dark output, as the existing
   scene code already intends.
5. Use `IDXGIOutput5::DuplicateOutput1` with formats `[R16G16B16A16_FLOAT, B8G8R8A8_UNORM]`,
   falling back to `IDXGIOutput1::DuplicateOutput`. The helper sets per-monitor-v2 DPI
   awareness first (hypothesis: required by DuplicateOutput1; harmless if not).
6. The helper blocks in `AcquireNextFrame(250 ms)` instead of polling with timeout 0, releases
   the frame immediately after the GPU copy, and caps at 60 Hz.

Why:
- RAM bar: a D3D11 device on the NVIDIA driver will not fit in a 30 MB engine, and releasing
  the device does not unload the driver DLLs. Only process exit returns the memory.
- No-hang bar: a thread stuck inside a driver call cannot be cancelled ("You cannot cancel the
  wait", AcquireNextFrame remarks) or safely killed. A process can. This is the direct answer
  to G HUB's sampler hanging until reboot.
- DD vs WGC (verified): removing the WGC capture border requires
  `RequestAccessAsync(Borderless)`, and "you must declare the graphicsCaptureWithoutBorder
  capability in your app's package manifest" - package identity again. DD needs no identity,
  no WinRT, draws no border, and only produces frames when the desktop changes.
- HDR (verified): plain `DuplicateOutput` "always converts the fullscreen surface to a 32-bit
  BGRA format"; `DuplicateOutput1` returns the original format. The scRGB tone-map path in
  `capture.rs` is only reachable through DuplicateOutput1, so the comment there about FP16
  arriving through DuplicateOutput is wrong and the call must change.
- Recovery (verified): on `DXGI_ERROR_ACCESS_LOST` (desktop switch, mode change, fullscreen
  switch) "the application must release the IDXGIOutputDuplication interface and create a new"
  one. `E_ACCESSDENIED` is the secure desktop (UAC, lock): wait and retry.
  `DXGI_ERROR_UNSUPPORTED` during mode changes: retry. `DXGI_ERROR_NOT_CURRENTLY_AVAILABLE`:
  the session limit of four duplicating applications is reached (SignalRGB and G HUB's sampler
  each take a slot) - surface this as a conflict, do not spin.

Consequence: the engine process meets the RAM bar in every mode. While Screen is active a
second process exists whose memory is driver-dominated; QUALITY.md reports engine, helper and
the sum separately and says plainly if the sum exceeds 30 MB. Capture sits behind a small
`FrameSource` seam so WGC can be added later if a machine cannot duplicate.

Sources:
https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_5/nf-dxgi1_5-idxgioutput5-duplicateoutput1
https://learn.microsoft.com/en-us/windows/win32/api/dxgi1_2/nf-dxgi1_2-idxgioutputduplication-acquirenextframe
https://learn.microsoft.com/en-us/windows/win32/direct3ddxgi/desktop-dup-api
https://learn.microsoft.com/en-us/uwp/api/windows.graphics.capture.graphicscapturesession.isborderrequired

## ADR-004 Per-device workers pull their own frames; there is no central 60 Hz render thread

Status: accepted. Replaces "one render thread + latest-value slots".

Decision: One worker thread per opened device. Each loop: take the current scene snapshot,
compute this device's frame from `(LED position, shared monotonic time, screen grid)`, skip the
write if it equals the last frame sent and the keepalive (2 s) is not due, write, then sleep to
the device's own cadence (cap 60 Hz; G560 about 16 Hz because of 4 packets x 15 ms). When the
effect is not animated (Solid, Off) workers block on a scene-change signal with the keepalive
as timeout.

Why: every v0.1.0 effect is a pure function of position and time, so a shared clock keeps
devices in phase without a canvas thread. A slow device never has frames rendered that it
cannot show, static effects cost nothing, and a blocked device blocks only itself. Timing uses
`std::thread::sleep` (high-resolution waitable timer on Windows 10 1803+ in current std); no
`timeBeginPeriod`, so the `Win32_Media*` features go.

Blocking facts (verified in hidapi 2.6.6 `windows_native/mod.rs`): `write` waits at most
1000 ms on the overlapped result; `send_feature_report` is a synchronous `HidD_SetFeature`
with no timeout. Rules that follow: any write error or timeout drops the handle and reopens
with backoff 250 ms to 8 s (a handle is never reused after a timed-out overlapped write);
shutdown never joins a worker, the process exits.

Consequence: a stateful effect later (ripples, audio) adds a shared effect-state object behind
the same sampling call; the worker model does not change.

## ADR-005 Device support = one descriptor row + a protocol family behind an I/O seam

Status: accepted. Refines plan item A.

Decision: `engine/src/hid.rs` becomes `engine/src/devices/{mod.rs, io.rs, logitech.rs,
razer.rs, asus_keyboard.rs, asus_aura.rs}`.

- `Descriptor`: model id, name, kind, VID, PID, interface, usage page, usage, protocol
  constructor, static layout. Adding a model of a known family is one row.
- `trait Io`: `write`, `feature`, `get_feature`, `read_timeout`. `HidIo` is real, `MockIo`
  records packets. Protocols only ever see `Io`.
- `trait Protocol`: `probe` (read-only positive identification, returns topology), `init`
  (enter direct mode; rerun after reopen and after resume), `write(frame)`, `release`
  (only where a known hand-back sequence exists), `min_interval`.
- Faults are typed: Gone, Busy (sharing violation), Timeout, Rejected. Rejected at probe parks
  the device until the next rescan; it is never hammered.
- Device identity for settings is `model` plus a stable instance suffix, so two identical
  devices cannot collide.
- Hard rules: probe before any write; volatile commands only (no Aura commit, no Razer
  variable-store, no Razer driver/software device mode - that would take DPI away from the
  mouse); a `--dry-run` engine flag logs packets through `MockIo` instead of sending.

The device inventory (devices, parts, LED positions, extents, default placement) lives in the
engine only and is published to the Studio over the bus. Core and Studio contain no device ids.

Packets checked today against the installed SignalRGB plugins (static reading, app-2.5.86):
- G560: `11 FF 04 3E zone 01 R G B 02`, 20 bytes, 15 ms pacing, interface 2 usage 0x0202. Matches.
- Basilisk V3: 91-byte feature report, transaction 0x1F, effect `0F 02` args `00 00 08 00 01`
  with size 6, frame `0F 03`, CRC = XOR of bytes 3..88. Matches. The reference selects any
  collection on interface 3; ours pins page 0x000C usage 0x0001 - confirm in bring-up with a
  serial-number GET that returns status 0x02 before any SET.
- Scope II NX: `00 C0 81 remaining 00` + 15 x (address, R, G, B), 65 bytes, interface 1,
  page 0xFF00. Matches.
- Aura 0B05:19AF: `EC 35 ch 00 00 FF`, `EC 40 (0x80|ch) start count`, 20 LEDs per packet,
  mainboard is direct channel 4, config reply `EC 30` with ARGB count at byte 6. Matches.
  The reference lists this board as 2 onboard LEDs + 2 12 V headers + 3 ARGB channels, so the
  "4 mainboard LEDs" in hid.rs are really 2 + 2 and must be modelled as separate parts.
  Topology comes from the config table with a per-board override, not a hard-coded `== 3`.
  The reference also sends `EC 52 53 00 01` at init (meaning not established); keep it behind
  a descriptor flag, off for the first live test, on only if ARGB header output is wrong.
- ROG monitor 0B05:1CBC: absent, untestable. Removed from the active registry; noted in
  docs/protocols as a candidate.

Protocol notes are written in our own words in `docs/protocols/`; no vendor code or tables are
copied into the repository.

## ADR-006 Core scene model is device-agnostic

Status: accepted. Schema change is free: nothing has shipped.

Decision: remove from core `placement(id)`, `extent(id)`, `Scene::zone`, `SPEAKERS`,
`Scene.headers`, `Scene.regions`, `Scene.custom_regions`, `Scene.disabled`, `Scene.overrides`
and every device id literal. Replace with:

- `Scene.placements: BTreeMap<"device/part", Placement>`.
- `Scene.devices: BTreeMap<device key, DeviceSettings>` with `enabled`, `brightness`,
  `color_override`, `strip_lengths`, `screen_regions` (optional per-LED rectangle used under
  Screen; this is what carries the G560 areas).
- `Inventory { revision, devices: [DeviceInfo { key, model, name, kind, parts: [PartInfo {
  key, name, kind, extent, home, spread, points }] }] }` produced by the engine.
- `Effect::animated()`, `Config.schema`.
- Sampling is `Scene::sample(x, y, t, grid)` plus `Scene::map(placement, extent, uv)`; a part's
  `spread` replaces the two hard-coded Screen kernels.

Existing effect math and its tests keep their outputs.

## ADR-007 IPC: shared-memory channels plus named events; settings.json is persistence only

Status: accepted. Replaces "poll settings.json mtime at 4 Hz" and "command files".

Decision:
- `core/src/bus.rs` is generalised to `Channel { name, capacity }` used four times:
  `status` (engine to Studio, about 10 Hz, only while a Studio is attached),
  `inventory` (engine to Studio, on change, 256 KiB),
  `control` (Studio to engine: live scene + enabled flag + revision),
  `grid` (capture helper to engine: fixed binary 576 x 3 + header).
- Named events in `Local\OpenChroma.v1.*`: `wake` (control changed), `stop`, `rescan`,
  `recover`. The Studio holds a named `ui` mutex while open; the engine skips status
  serialisation when it is absent.
- The Studio is the only writer of `settings.json`, debounced 500 ms after the last change and
  on close. The engine reads it once at start and never writes it.
- `storage::command` (empty files in the state folder) is deleted.

Why: a leftover `stop` file would end the engine at its next start; 4 Hz polling adds up to
250 ms lag to every slider move; saving with `sync_all` on every drag tick stalls the UI
thread and hammers the disk (which may not be NTFS). Events cost nothing while idle.

Defects to fix in the same package:
- `Publisher::new` reads `GetLastError()` after the temporary name buffer has been freed. Bind
  the name to a local so the allocation outlives the check.
- `status()` parses JSON while holding the cross-process mutex. Copy the bytes out, release,
  then parse. Publishing happens on the control thread, never on a device worker.
- Neither executable requests elevation. An elevated engine would create objects a normal
  Studio cannot open for write.
- `save`/`load` get a short retry on sharing violations.

Sizing check (asked): the 64 KiB status map is adequate. 576 preview cells serialise to at most
about 8 KiB and are sent only while Screen is active.

## ADR-008 Hot-plug and resume are event-driven

Status: accepted. Replaces "rescan every 2 s".

Decision: `CM_Register_Notification` with a device-interface filter on the HID class, and
`PowerRegisterSuspendResumeNotification(DEVICE_NOTIFY_CALLBACK)`. Both callbacks only set an
event; the control thread rescans (debounced 500 ms) or, on resume, forces `init` and a full
resend on every device. A rescan also runs on a `rescan` event and after any worker fault.
There is no periodic enumeration.

Why (verified): CM_Register_Notification is the documented choice for Windows 8+ and needs no
window or message pump; its remarks require the callback to return quickly. A full HID
enumeration every 2 s would by itself threaten the 1 % CPU bar. Devices fall back to firmware
lighting after sleep, so resume must re-initialise.

Sources:
https://learn.microsoft.com/en-us/windows/win32/api/cfgmgr32/nf-cfgmgr32-cm_register_notification
https://learn.microsoft.com/en-us/windows/win32/api/powerbase/nf-powerbase-powerregistersuspendresumenotification

## ADR-009 Conflicts: coexist by default, close only on request, never touch startup

Status: accepted; the per-device matrix below is a hypothesis until bring-up fills it in.

Decision:
1. The engine never stops or kills anything. It self-heals with the 2 s keepalive (mode +
   frame) and reports `Busy` when an open fails with a sharing violation.
2. Detection is read-only and lives in the Studio: process snapshot plus service status query
   (both work for a standard user).
3. "Close for this session" acts in order: WM_CLOSE to the program's top-level windows, wait
   3 s, `TerminateProcess` for processes owned by the same user. Anything that is a service or
   runs elevated goes into one UAC prompt that runs `OpenChroma.exe --stop-services <ids>`,
   which sends SERVICE_CONTROL_STOP to a fixed allow-list and exits. It changes no start type,
   no startup entry, no file. Everything returns at next sign-in.
4. Before closing, the panel states what the user loses for the session (software macros, DPI
   overlays, key remaps handled by that program). Onboard device profiles are untouched.
5. Allow-list for the elevated step: `LightingService` first. `ArmouryCrate.Service` and the
   ASUS fan/power services are never stopped (the plan preserves fan and power behaviour). If
   `LightingService` comes back, the panel says so.

Matrix to confirm:
| Device | Suspected writer | Level | Expected need |
|---|---|---|---|
| G560 | lghub_agent (+ tray, UI) | user | close if a dynamic G HUB effect is active |
| Basilisk V3 | RazerAppEngine | user | close; Chroma SDK services probably idle afterwards |
| Scope II NX, Aura controller | LightingService | service, admin | coexists with a static Aura effect; stop for certainty |
| all + screen capture | SignalRgb app/service | user + service | close app; it also holds a duplication slot |
| devices with a LampArray collection | Windows Dynamic Lighting | OS | user toggle, ADR-002 |

Permanent replacement (uninstalling or disabling vendor software) is a user decision and is
documented as manual steps in the README, not automated.

## ADR-010 Formatting and lint gates

Status: accepted.

Decision: commit the current tree as a baseline, then run `cargo fmt --all` as one commit that
contains nothing else, before any parallel work starts. `scripts/verify.ps1` enforces
`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`,
`cargo test --workspace --all-features`, and a release build. Both executables use
`#![windows_subsystem = "windows"]`. Release profile adds thin LTO and `codegen-units = 1`;
panics keep unwinding so one worker cannot take the engine down.

Why: the dense one-line style in core hides exactly the kind of defect listed in ADR-007, and
an unformatted tree makes every later diff unreviewable. Doing it once, first, avoids merge
conflicts between parallel implementers.

## ADR-011 How the resource bars are measured

Status: accepted.

Decision: CPU = process (kernel + user) time delta / (wall time x logical processors), the Task
Manager figure, over 60 s; the per-core figure is reported beside it. RAM = peak working set,
with private working set alongside. Runs: Solid, Wave, Screen with a moving desktop, each with
the Studio closed. For Screen, engine and helper are reported separately and summed. A missed
bar is written down as missed.

## ADR-012 v0.1.0 hardware scope

Status: accepted for 0.1.0; superseded for memory by ADR-013.

Decision: v0.1.0 covers the four USB HID devices present: G560, Basilisk V3, Scope II NX and
the Aura controller including its 12 V and ARGB headers. DDR5 memory and the ZOTAC RTX 4080
SUPER are out of v0.1.0: both need SMBus/I2C access (PawnIO only, not installed, driver install
needs admin and consent), neither has been positively identified as having addressable
lighting, and writing to a DDR5 bus on a guessed address is excluded by the plan. They get a
`Io` implementation in a later version; nothing in ADR-005 has to change for that.

## ADR-013 Memory lighting over SMBus through PawnIO; GPU stays out

Status: accepted (0.2.0).

Decision:
1. SMBus access goes only through PawnIO (signed driver, installed by the user with winget
   `namazso.PawnIO`) and the signed `SmbusPIIX4.bin` module from PawnIO.Modules 0.2.12,
   embedded unchanged (LGPL-2.1, `vendor/pawnio-modules/`). WinRing0 and any other raw port
   driver are never used. Only port 0 of the AMD PIIX4 controller is selected. Every transfer
   takes the shared `Global\Access_SMBUS.HTP.Method` mutex that other SMBus tools use.
2. The bus layer refuses 0x10-0x1F and 0x48-0x57 (DDR5 SPD hub, PMIC, thermal sensor) and
   anything above 0x7F, whatever the caller asks.
3. Discovery, once per process, is reads only: a plain read at 0x70-0x77, then the ENE
   signature (read byte data at 0xA0-0xAF must return 0x00-0x0F) on each address that answers.
   A device is only driven after that, a firmware name on the allow-list and a sane LED count.
   Nothing but the ENE register pointer is written before that.
4. Volatile commands only: direct mode on/off (0x8020) and the 0x01 apply (0x80A0). The flash
   save (0xAA to 0x80A0) and the address remap (0x80F8/0x80F9) are never written.
5. Long block writes are used only after a near-black test block reads back exactly;
   otherwise 3-byte blocks. The SMBus driver waits on the bus for each byte, so bus bytes are
   the CPU cost: frames are compared after colour shaping and only changed blocks are sent,
   at up to 25 Hz.
6. ENE memory drives its LEDs linearly, where keyboards and mice correct in firmware, so mixed
   colours washed out to white. Colours are shaped for memory: the brightest channel keeps its
   level and the others follow (c/peak)^2.2. A plain 2.2 gamma was tried and rejected: it
   halved the level at 72 % brightness. The maintainer checked the result on the hardware.
7. PawnIO's device only opens for administrators. Without it, memory lighting is off and the
   engine says why (status warning); everything else keeps working.
8. GPU (the test machine's NVIDIA card, 19DA:4702): not supported. A read-only NvAPI I2C scan of ports
   0-7 found no known RGB controller (one unknown responder on port 2, 0x25), and the protocol
   is not public. Guessed writes could persist or blank the display, so nothing is sent.

## ADR-014 Admin engine at sign-in; opt-in "turn off permanently" for vendor lighting

Status: accepted (0.2.0). Amends ADR-009, whose "never touch startup" stays the default.

Decision:
1. "Start with Windows" registers the scheduled task "OpenChroma Engine": logon trigger for the
   current user, highest available rights, no time limit, runs on battery, one instance. It is
   created from XML by an elevated `OpenChroma.exe --install-task` (one UAC prompt) and
   replaces the old HKCU Run value. Turning it off removes both. The studio runs the task to
   start the engine when it exists, so the engine is elevated without further prompts.
2. Named objects (shared memory, events, mutexes) carry an explicit DACL for the user, SYSTEM
   and Administrators plus a medium integrity label, so an elevated engine and a
   medium-integrity studio interoperate.
3. "Turn off permanently" is offered only for services on the ADR-009 allow-list. An elevated
   `--disable-services` sets the start type to Disabled, stops the service and records the
   previous start type in `state/turned-off-services.json`. "Restore" puts that type back and
   starts automatic services. ArmouryCrateService and the ASUS fan/power services stay
   unreachable.
4. The task passes `--home <studio state folder>` to the engine, and elevated helpers get the
   same argument, so an engine installed where only admins can write still shares settings
   with the studio. The task XML goes to the Task Scheduler COM API as a string (no temp file).
   The previous start type is saved (temp file + rename) before a service is changed, a
   damaged record stops the helper without writing, and Restore touches recorded services only.
5. Trade-off: an elevated engine started from a folder the user can write lets any program of
   that user replace it. The README recommends a Program Files install for the admin task.
6. Why: ArmouryCrateService restarts LightingService, which then fights OpenChroma for the
   keyboard (visible flicker). The maintainer chose to disable it; this makes that choice
   reversible from the app instead of a manual services.msc step.

---

ADR-015 to ADR-026 are the v0.3.0 design (2026-12-16). Work packages: PLAN.md.

## ADR-015 The tray icon lives in a third, medium-integrity process: `openchroma-agent.exe`

Status: accepted (0.3.0).

Decision:
1. A new crate `agent` builds `openchroma-agent.exe`: raw Win32 through `windows-sys`, one
   hidden top-level window, one message loop. No egui, no COM, no network. It owns the tray
   icon (`Shell_NotifyIconW`, re-added on the `TaskbarCreated` broadcast, which a
   message-only window would not receive) and the session-side inputs of ADR-016 and ADR-019.
2. It runs at the integrity level of whoever started it: the studio on launch, or the HKCU Run
   value `OpenChroma Tray` at sign-in (written without elevation when Start with Windows is
   on, removed when it is off). The elevated engine never starts it. "Open" is therefore a
   plain `CreateProcess` of the sibling `OpenChroma.exe`: nothing has to be de-elevated.
3. Menu: **Open OpenChroma** (default item, also left click), **Lighting** (check item),
   **Profiles** (submenu, radio mark on the active one), **Pause automation** (only when a
   rule exists), **Start lighting engine** (only while the engine is not running; runs
   `OpenChroma.exe --start-engine`, which reuses the task-or-spawn logic and opens no window),
   **Quit OpenChroma**. Quit signals `stop` to the engine, `Quit` to an open studio and ends
   the agent; devices go back to their own lighting.
4. Closing the studio window ends the studio process as before (all UI memory freed). Engine
   and agent keep running. The first close shows one tray balloon saying so. Settings:
   "When I close the window: keep my lights running (default) / quit OpenChroma" and "Show
   tray icon" (default on). With the icon off the agent still runs, without an icon, while a
   hotkey, an automation rule or a reactive effect needs it; otherwise it is not started.
5. Tray state comes from the engine's instance mutex (alive or not) and from `settings.json`,
   read when the menu opens. The agent never makes the engine publish status.

Why:
- Tray inside the engine (real contender: no third process): the engine is elevated
  (ADR-014). A tray there puts a window and a message loop into an admin process, and opening
  the studio needs a de-elevation trick (shell token or Explorer automation) that fails when
  Explorer is not the shell. Hotkeys, the foreground watcher and key capture would then also
  run elevated.
- Studio kept alive hidden: keeps its GL context and UI memory, against the README promise
  that closing frees them. As with capture (ADR-003), graphics-driver memory only goes back
  when the process exits.

Consequence: three long-lived roles (engine, agent, studio on demand). The agent is measured
and reported on its own (ADR-026). Targets, hypothesis until measured: under 6 MB working
set, about 0 % CPU when idle.

## ADR-016 Who may change what: commands are persistent, overrides are temporary

Status: accepted (0.3.0). Amends ADR-007 ("the Studio is the only writer of settings.json").

Decision:
1. **Commands** are user choices that persist: lighting on/off, switch profile, next/previous
   profile, brightness step. Sources: tray menu and hotkeys. While a studio is open the agent
   forwards them on a new `command` channel plus `command` event and the studio applies and
   saves them. While no studio is open the agent applies them itself with the same functions
   (`core::profiles`, moved out of the studio) and sends `Control` to the engine.
2. Every load-modify-save of `settings.json` happens under a named mutex `settings`
   (`core::storage::with_settings_lock`). The studio holds it for its saves too. The engine
   still never writes the file.
3. **Overrides** are automatic and never persist: lights off on lock, display off or idle,
   idle dimming, and a per-app look. The agent publishes one `Override { revision, reason,
   enabled: Option<bool>, dim: Option<f32>, look: Option<Scene> }` on a new `override`
   channel. The engine composes it over the control scene: placements, strip lengths and
   per-device settings always come from `Control`; effect, colours and speed come from
   `look` when present; `enabled` is the AND of both; brightness is multiplied by `dim`.
   Precedence inside the agent: off beats dim beats per-app look.
4. The engine reports the active `override_reason` in `Status`; the studio shows it as a
   banner with "Pause automation". Clearing the override restores the user's scene exactly,
   because nothing was written.
5. The engine tells the agent what it needs on a small `needs` channel plus event, written
   only on change: `{ keys: bool, audio: bool }`. This is how key capture stays off unless
   an active effect uses it (ADR-019).

Why: per-app switching that rewrites the saved profile fights the open studio and loses the
user's choice when the game closes. A separate override keeps ADR-007's single source for
scene edits and makes automation reversible by construction.

Consequence: `Config` grows an `app` block (tray, close behaviour, hotkeys, rules, idle and
lock options, community opt-in), `device_names` and `experimental_devices`; `SCHEMA` becomes
3. Schema-2 files load unchanged through serde defaults; the first 0.3.0 save keeps a copy
as `settings.v2.json`. A 0.2.0 build cannot read a file that uses the new effects.

## ADR-017 User-made effects are a declarative layer stack, not code

Status: accepted (0.3.0).

Decision: an effect is an `EffectDef`: 1 to 8 layers, bottom first. A layer is a `source`
(closed, tagged enum), a `blend` (normal, add, multiply, screen, lighten), an `opacity`, an
optional `drive` (opacity follows bass, mid, treble, level, beat or key activity) and an
optional list of device kinds it applies to. Sources in format 1:

| Source | What it is |
|---|---|
| solid, breath, wave, spectrum, aurora, screen | the 0.2.0 effects, same math |
| gradient | up to 8 stops (16 in format 2, ADR-028); linear, radial or angular; scale, scroll speed, wrap |
| noise | 2D value noise over time through a stop list |
| sparkle | starlight: per-LED twinkles from a hash of LED identity and time slot |
| ripple | rings or glows from key presses, plus optional ambient "rain" drops |
| audio | level, bars or spectrum along x, y or radius |

Colours are `primary`, `accent` (bound to the scene's two colour pickers, so any shared
effect can be recoloured in one click) or a fixed RGB. The ten built-ins (the old seven plus
Ripple, Starlight, Music) are `EffectDef` constants; `Effect::Custom` renders `Scene.custom`.
A scene embeds its effect, so profiles and the engine never depend on library files.

Rendering: `Scene::program()` resolves the stack once per scene change into a `Program`
(colours bound, constants precomputed). Per LED the engine runs the layers in order. Every
source is a total, allocation-free, stateless function of position, LED seed and the frame
inputs (ADR-018). `Program::needs()` reports clock, screen, keys and audio use; workers
sleep when nothing can change.

Why:
- Safety: the engine is elevated and takes scenes from medium-integrity processes and from
  strangers' files. A closed enum with range-checked numbers has no parser for code, no
  loops and no memory growth. Validation is one function, fuzzable.
- CPU: worst case 8 layers x 200 LEDs x 60 Hz is about 96,000 source evaluations a second,
  estimated at tens of nanoseconds each. The budget is measured, not assumed: PLAN F1 sets
  under 150 microseconds per 200-LED frame.
- Ease: every parameter is a slider, a colour or a dropdown. No syntax to learn.
- WASM (rejected): a runtime inside the elevated engine costs megabytes against the 30 MB
  bar, needs fuel metering, and ships opaque binaries nobody can review in a community
  library. An expression language (real contender) is more expressive but needs a parser
  and VM and is hard for non-programmers. Format 1 leaves room: a later `expr` source can be
  added as a new `kind` under a new format version without changing anything else.

Consequence: the legacy effects must keep their exact output (golden test captured from
0.2.0 before the refactor). Unknown `kind` or a higher format version is refused with "made
with a newer OpenChroma", never guessed.

## ADR-018 Frame inputs: one struct, stateless sources, exact event time

Status: accepted (0.3.0). Extends ADR-004 (its "shared effect-state object").

Decision: rendering takes `Frame { time: f32, now_ms: u64, grid: &[Rgb], keys: &[KeyEvent],
audio: Audio }`.
- `time` stays `clock_secs()`. `now_ms` exists because an f32 holding seconds of the day
  resolves only 7.8 ms late in the day; event ages are computed as `now_ms - at_ms` in
  integers, then converted.
- `keys`: at most 16 recent `KeyEvent { at_ms, x, y }` in canvas coordinates. The engine's
  control thread converts the agent's keyboard-relative positions through the placement of
  the first keyboard part (canvas bottom centre when there is none) and bounds-checks them:
  positions clamped to 0..1, times within the last 5 s.
- `audio`: `Audio { level, bass, mid, treble, bands: [f32; 16], beat_ms }`, already smoothed
  and gain-normalised by the helper (ADR-020).
- Nothing accumulates between frames. Sparkle and rain derive from hashes of time slots;
  ripples from event age. The studio preview therefore matches the hardware, and a worker
  that restarts loses nothing.
- Readers: only the engine control thread reads the cross-process channels and swaps an
  `Arc` snapshot into `Shared` (ADR-007 rule kept: no channel I/O on device workers). The
  studio opens the same `input` and `audio` channels read-only for its preview.

IPC additions (all in `core/src/ipc.rs`): channels `input` (binary key ring, 16 events),
`audio` (binary, 64 bytes), `override`, `command`, `needs`, `agent` (agent status for the
settings screen: failed hotkeys, capture on/off); events `input`, `command`, `needs`,
`agent.quit`; roles `agent`, `audio`. The control loop wakes on `input`; while audio is
needed its timeout is 16 ms, as for Screen today.

## ADR-019 Reactive typing reads keys in the agent with Raw Input; positions only, never stored

Status: accepted (0.3.0).

Decision:
1. Capture lives in the medium-integrity agent, never in the elevated engine: Raw Input for
   the keyboard collection (usage page 1, usage 6) with `RIDEV_INPUTSINK` on the agent's
   window. No `WH_KEYBOARD_LL` hook: nothing is injected into the input path and a slow
   agent cannot delay typing.
2. It is registered only while the engine's `needs.keys` is set and lighting is on, and is
   removed (`RIDEV_REMOVE`) as soon as that ends. No reactive effect, no registration.
3. On key-down the agent maps the scan code to a position on a standard keyboard outline
   (`core::keys::position`), stamps it and writes the ring. Virtual keys and characters are
   never read; key-up events and repeats are discarded; no modifier state is kept.
4. Honest limit: a position identifies a key. So the ring is treated as sensitive: it holds
   16 events, lives only in session-local shared memory with the existing user-only DACL,
   is dropped by readers after 5 s, and is never logged, saved, put into `Status`,
   diagnostics or any file, and never leaves the machine. Engine and agent contain no
   network code (gate in ADR-022).
5. Hypothesis: a medium-integrity sink does not see keys typed into elevated windows
   (UIPI). That is acceptable and slightly better for privacy; ripples pause there.

Why: a global hook inside an admin process is exactly what a keylogger looks like and what
antivirus flags. Raw Input in an unprivileged process sees no more than any program the
user runs, and only while the user picked a reactive effect.

Source: https://learn.microsoft.com/en-us/windows/win32/inputdev/about-raw-input
(background delivery with RIDEV_INPUTSINK, verified).

## ADR-020 Music runs in a second helper process fed by WASAPI loopback

Status: accepted (0.3.0). Same pattern as ADR-003.

Decision:
1. `openchroma-engine.exe --audio` is a helper started by the engine only while an active
   effect needs audio, in the kill-on-close job, stopped 5 s after the need ends. The
   capture supervisor's state machine is generalised and reused, not copied.
2. It opens the default render endpoint in shared mode with `AUDCLNT_STREAMFLAGS_LOOPBACK`
   and reads packets on a 10 ms timer. No capture (microphone) endpoint is ever opened. It
   reopens on device invalidation and when the default endpoint changes.
3. Analysis in the helper: mono mix, 1024-sample Hann window, hand-written radix-2 FFT, 16
   log-spaced bands from 40 Hz to 16 kHz, overall level, bass/mid/treble, slow peak tracking
   for gain, attack/release smoothing, bass-flux beat time. It publishes one 64-byte
   `AudioFrame` (heartbeat, state, levels as bytes) about 60 times a second. Samples never
   leave the helper and are never stored.
4. Watchdog as for capture: heartbeat older than 3 s means kill and respawn with backoff;
   stale audio for more than 1 s renders as silence.

Why (verified, learn.microsoft.com "Loopback Recording"): loopback is opened on the
rendering endpoint with `eRender` and `AUDCLNT_STREAMFLAGS_LOOPBACK`, works in shared mode
only, and captures the system mix. Event-driven loopback needs Windows 10 1703; a timer
works everywhere. In-engine capture (rejected) loads the COM and audio stack into the
30 MB process for good and puts a thread into audio-driver calls that cannot be cancelled;
a helper can be killed. The agent (rejected) is optional and must not be required for an
effect to work headless.

Consequence: a third possible process while Music is active; its RAM is driver and audio
DLLs and is reported apart from the engine. Targets, hypothesis until measured: under
12 MB, under 0.2 % CPU.

Source: https://learn.microsoft.com/en-us/windows/win32/coreaudio/loopback-recording

## ADR-021 Effect files and share codes: one versioned format, strict validation

Status: accepted (0.3.0).

Decision:
1. One shareable unit, the effect file (`*.ocfx.json`, UTF-8 JSON, at most 64 KiB):
   `{ "format": "openchroma.effect", "version": 1, "id", "name", "author", "description",
   "license", "tags", "revision", "defaults": { "color", "accent", "speed" }, "effect": {
   "layers": [...] } }`. A "preset" is simply an effect file whose layers use the built-in
   sources; there is no second format. Device layout, device keys and per-key paint are
   machine-specific and are never part of it.
2. Validation (`EffectDef::validate` plus `library::parse`) treats every file and code as
   hostile: `deny_unknown_fields`; `format` and `version` checked first; 1..=8 layers, at
   most 8 stops; every number finite and inside its declared range; `id` matches
   `[a-z0-9-]{1,48}` and is the only thing a file name is built from; name and author at
   most 48 characters, description 280, 8 tags of 24; control characters removed; text is
   shown as plain text only. A file either passes whole or is refused with a reason.
3. Share code: `OC1-` followed by unpadded base64url of `[flags][raw deflate of the minified
   JSON][FNV-1a 32 of the JSON]`. Inflation is capped at 64 KiB
   (`miniz_oxide::inflate::decompress_to_vec_with_limit`, crate already in the lock file at
   0.8.9), codes at 12,000 characters. The checksum catches paste damage; it is not a
   signature. There are no accounts, so there is nothing to sign with.
4. Versioning: readers accept `version <= 1`. Changing the meaning of an existing field or
   adding a source kind bumps the version. Newer files are refused with "needs OpenChroma
   x.y or later" (`min_app` is informational).
5. Local library: `<state>/library/<id>.ocfx.json`, at most 500 items, written atomically.
   Applying an item copies its effect into the scene.

Why: one format means one validator and one editor. Embedding by copy keeps profiles and
the engine independent of the library folder and of the network.

## ADR-022 Community library: opt-in, studio-only network, static index

Status: accepted (0.3.0). Owner decision (a).

Decision:
1. Off by default. Settings holds "Community library" with a plain-language note: when on,
   OpenChroma downloads a public list and the effects you pick from the address shown; the
   host sees your IP address like any website; nothing about you or your devices is sent.
   Until that switch is on, no code path may open a connection.
2. Requests happen only on a user action: opening the Community tab, Refresh, Get. No
   background polling, no update check, no telemetry. GET only, no cookies, no credentials,
   no query strings, User-Agent `OpenChroma/<version>`.
3. The client lives in the studio only (`studio/src/community/`), on WinHTTP through
   `windows-sys` (`Win32_Networking_WinHttp`): OS TLS, certificate store and proxy; no new
   crates. HTTPS only, redirects to HTTP refused, 10 s timeouts, body caps of 1 MiB for the
   index and 64 KiB per effect. Hashes use the OS (BCrypt SHA-256).
4. Index location is configurable: an `https://` URL or a local folder path (offline and
   self-hosted libraries, and how the client is tested without any network). An empty
   field means the official public library (`DEFAULT_COMMUNITY_INDEX`, a static GitHub
   repository); nothing is contacted until the opt-in switch is on. Revised for 0.3.0
   when the public library repository was created.
5. Index format, documented in `docs/community-index.md`: `{ "format": "openchroma.index",
   "version": 1, "name", "updated", "submit_url", "items": [ { "id", "name", "author",
   "description", "tags", "revision", "format_version", "path", "sha256", "size", "needs"
   } ] }`. `path` is relative, may not contain `..`, a scheme or a leading slash, and is
   resolved under the index location only. A download is accepted only if size and SHA-256
   match and it then passes ADR-021 validation. Downloads go to the local library; nothing
   runs from the network.
6. Publishing needs no account in OpenChroma: Share offers "Copy share code", "Save file"
   and, when the index names a `submit_url`, "Submit to the community", which opens the
   browser at that page with `title` and `body` prefilled (body carries the share code).
   If the URL would exceed 6,000 characters the code goes to the clipboard and the page
   opens with a paste instruction. The app itself sends nothing.
7. Gate: engine, agent and core contain no network API. `scripts/verify.ps1` fails on any
   match for WinHTTP, WinINet, `std::net`, sockets or URL monikers in those crates and
   checks the running engine and agent load no WinHTTP or WinINet module.

Why (verified, docs.github.com "Creating an issue from a URL query"): `title`, `body` and
`template` are supported query parameters, and an over-long URL returns 414. WinHTTP keeps
the dependency tree unchanged; a Rust HTTP+TLS stack (rejected) adds megabytes and its own
certificate handling for a feature most users never switch on.

Source: https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/creating-an-issue

## ADR-023 Generic HID LampArray devices are driven directly over hidapi, on by default

Status: accepted (0.3.0). Owner decision (b). Amends ADR-001, which stays true for WinRT.

Decision:
1. `engine/src/devices/lamparray/` implements the HID Lighting and Illumination page (0x59,
   top-level usage LampArray 0x01) as a protocol behind the existing `Io` seam. `scan`
   matches the usage page and usage for any VID and PID. A device that also matches an
   active native descriptor row is driven natively only; its LampArray collection is listed
   by `--probe` as "handled by the native driver".
2. Report ids and field sizes belong to the device, so the driver parses the HID report
   descriptor (`HidDevice::get_report_descriptor`, present in hidapi 2.6.6, verified on
   docs.rs) into a field map and builds every report from it. `Io` gains
   `report_descriptor`. Hypothesis: the windows-native backend returns a usable
   reconstructed descriptor; fallback is `HidP_GetValueCaps` through the `windows` crate.
3. Probe (reads only): LampArrayAttributesReport (lamp count, bounding box, kind, minimum
   update interval), then per lamp a LampAttributesRequestReport followed by
   LampAttributesResponseReport reads. Refused: 0 lamps, more than 2,048 lamps, a
   descriptor missing any required usage. Lamps that are not programmable are skipped.
4. Init writes LampArrayControlReport AutonomousMode = 0. Frames go out as
   LampMultiUpdateReport in the device's batch size with LampUpdateComplete on the last
   report only, or as one LampRangeUpdateReport when the whole frame is one colour. Release
   writes AutonomousMode = 1. Nothing in the standard is persistent, so the no-flash rule
   holds by construction.
5. Layout comes from the device: x and y positions normalised by the bounding box, part
   extent from its size in millimetres at the scale the existing keyboard uses, device
   kind from LampArrayKind, name from the HID product string. Key:
   `lamparray-<vid>-<pid>#<instance hash>`. Frame interval: the device's minimum, clamped
   to 16 ms..1 s.
6. Windows Dynamic Lighting stays a conflict the user resolves (ADR-002). Hypothesis:
   Windows opens these collections shared, so hidapi can open them too, and with "Use
   Dynamic Lighting on my devices" off Windows leaves the device alone. The 2 s keepalive
   re-sends AutonomousMode = 0 with the frame, as for every other device.

Why (verified): ambient control through WinRT needs package identity (ADR-001), a
HID-direct driver does not. Microsoft's reference descriptor (ArduinoHidForWindows,
`LampArrayReportDescriptor.h`) declares all six reports as Feature reports on page 0x59
with usages 0x02 attributes, 0x20 request, 0x22 response, 0x50 multi update (8 lamps per
report there), 0x60 range update, 0x70 control with AutonomousMode 0x71. Microsoft states
devices are compatible "via a native FW implementation, or through a VHF driver" and that
all Logitech G LIGHTSYNC devices are supported, which is the likely origin of the G560's
`&LAMPARRAY` node (ADR-001's software-node hypothesis).

Consequence: any standards-following device works with no descriptor row. Nobody here owns
a known firmware LampArray device, so 0.3.0 ships this driver verified against mocks and,
if PLAN X1 finds a node on the test hardware, a read-only live probe. QUALITY.md must say so.

Sources:
https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/dynamic-lighting-devices
https://github.com/microsoft/ArduinoHidForWindows (src/LampArrayReportDescriptor.h)
https://docs.rs/hidapi/2.6.6/hidapi/struct.HidDevice.html

## ADR-024 Experimental devices: a tier in the descriptor table behind one switch

Status: accepted (0.3.0). Owner decision (b). Extends ADR-005.

Decision:
1. `Descriptor` gains `tier: Verified | Experimental`. Verified means driven on real
   hardware by this project. Experimental rows are matched, probed and driven only while
   `Config.experimental_devices` is on (default off; carried live in `Control.experimental`
   and in `devices::ScanOptions`). Switching it off stops and releases those workers.
   `DeviceInfo.experimental` lets the studio badge them and ask the user to report back by
   hand. Turning the switch on shows what it means first.
2. Rules for every experimental family, enforced by tests on `MockIo`: read-only probe with
   positive identification before any write; volatile commands only; the family's known
   save, commit, profile and firmware opcodes are listed in its protocol note and a test
   proves no packet from init, write or release carries them; no device-mode switch that
   takes buttons, DPI or macros away from firmware (ADR-005).
3. In 0.3.0 (PLAN D2), chosen because each reuses a protocol already proven here:
   - more Razer devices on the 90-byte extended-matrix protocol the Basilisk V3 uses
     (`Family::RazerMatrix` with transaction id and matrix size per row);
   - more ASUS Aura USB controllers of the `EC` report family, whose topology is already
     read from the device's config table;
   - Logitech HID++ 2.0 wired devices with the colour LED effects feature, found through
     the root feature lookup the G560 probe already performs.
4. Optional stretch (PLAN D3), new code paths nobody here can test: Corsair Lighting Node
   and Commander Pro LED channels; Intel i801 SMBus for ENE memory through PawnIO's signed
   `SmbusI801` module (same address refusals as ADR-013).
5. Not in 0.3.0:
   - MSI Mystic Light USB: excluded. OpenRGB's tracker carries reports of MSI RGB
     controllers that stopped answering after a mode write (issue 389), and the project
     kept its Mystic Light code disabled by default over them (as reported; R2 confirms the
     current state). Untested writes there are not acceptable under "never write flash".
     It needs a tester with the board and a per-board allow-list first.
   - SteelSeries: protocols differ per model, so one family buys little. Candidate later.
   - A bridge to a running OpenRGB server (real contender for "any device"): deferred. It
     puts a socket in the engine or another helper and makes OpenChroma depend on a second
     lighting app that is itself a conflict.
6. Exact ids, transaction bytes, matrix sizes and function numbers come from PLAN R2's
   sourced table, written in our own words. No row is added from memory.

Sources: https://gitlab.com/CalcProgrammer1/OpenRGB/-/issues/389,
https://gitlab.com/CalcProgrammer1/OpenRGB/-/merge_requests/2875 (PawnIO PIIX4 and i801
modules; "i801 isn't very well tested").

## ADR-025 Ease-of-use scope for 0.3.0: what a Chroma-class app needs, and what is bloat

Status: accepted (0.3.0).

In:
- First run: one dismissible card on the desk (devices found, conflicts hint, arrange your
  desk, offer Start with Windows). No wizard.
- Device naming: `Config.device_names`, global across profiles, shown everywhere the model
  name is today.
- Per-key and per-LED editing: `DeviceSettings.led_colors` (LED index to colour), painted
  on the desk canvas for the selected device. A painted LED beats the effect; Off still
  wins. Works for any device, not only keyboards.
- Per-app looks: rules `{ exe file name, profile }` matched against the foreground window's
  process (`SetWinEventHook(EVENT_SYSTEM_FOREGROUND)`), applied as an override (ADR-016).
  Executable names are compared in memory and never logged.
- Hotkeys through `RegisterHotKey`: lighting on/off, next and previous profile, brightness
  up and down. Unbound by default; a refused binding is shown in Settings.
- Lights off when the display turns off (default on), when the PC is locked (default off),
  and off or dimmed after N idle minutes (default never). On suspend the engine sends black
  before the system sleeps.
- Restore defaults: reset this profile's effect, or reset everything (the old settings file
  is kept as `settings.<time>.bak.json`; the turned-off-services record is not touched).
- Copy diagnostics: the status JSON, which already carries no paths.

Out, as bloat or against the privacy stance: time-of-day brightness schedules, game
integrations and SDK servers, cloud sync, accounts, an update checker, importing other
vendors' profiles, macros and DPI.

## ADR-026 Resource bars with more processes

Status: accepted (0.3.0). Extends ADR-011.

Decision: the bars stay on the engine process: under 30 MB, under 1 % CPU on standard
effects (now including Ripple, Starlight and Music), under 2 % for 60 fps screen sampling.
`scripts/measure.ps1` also samples the agent and the audio helper and reports each beside
the engine and the sum. A missed target is written down as missed.

Known risks against the bars:
- Starlight and Music change every LED every frame, so the write-skip that makes static
  scenes free does not apply. HID devices cost about what Wave costs (0.06 % measured).
  ENE memory does not: Aurora already sits at about 1.05 % with two sticks. PLAN O1 must
  cut memory bus time (skip sub-threshold changes, lower cap) or 0.3.0 records a miss.
- Custom stacks: bounded by 8 layers and by the F1 frame budget; a stress scene is part of
  the measurement set.
- The control loop runs at 16 ms while audio is needed, as it does for Screen.
- Elevated parsing: the engine now reads `override`, `input` and `audio` written by
  medium-integrity processes. All are fixed-size or validated like `Control`; a panic in a
  worker still only restarts that worker.

## ADR-027 ASUS board RGB LED switch: the one stored write

Status: accepted (0.3.2). Owner approved setting the item to on, as Armoury Crate does.
Amends the volatile-only rule of ADR-005 for one item.

Context: Armoury Crate sets the ATK item "RGB LED S0 Switch" (0x13060040) to 0 when its
saved profile is dark. With it at 0 the Aura controller accepts every packet and nothing
lights, for any program. Packets were proven identical to Armoury Crate's (ETW USB capture).

Decision:
1. At hardware start, when `Config.asus_board_switch` is true (default), the engine reads
   the item through the ASUS `atkexCom.axdata` COM server and, only if it is 0, sets it to 1
   with the same call Armoury Crate uses (`iAcpiSetItem(id, 1, 1)`).
2. Never 0, never any other ATK item, never BIOS options through WMI.
3. COM runs on its own thread with a 10 s timeout; any failure is logged and the engine
   carries on.
4. Settings has a switch to turn the behaviour off. The README states the exception.

Evidence: the read path ran on the test board; the 0 -> 1 write path matches Armoury
Crate's logged call but was not exercised by OpenChroma on hardware.

## ADR-028 Gradient fills and effect format 2

Status: accepted (0.4.0). Owner request: key-press colours (and similar layers) take a
gradient, from ready-made ones or one the user builds on a bar with markers.

Decision:
1. `breath`, `sparkle`, `ripple`, `reactive` and `audio` take an optional
   `gradient: { stops, by }`. `by` is `progress`, `distance`, `random` or `position`; each
   source defines what those mean (docs/effect-format.md). A gradient wins over `rainbow`
   and the single colour. Rendering stays a stateless function of the LED, the frame and
   the event (ADR-018): a press's random point is a hash of its time.
2. Gradients hold up to 16 stops (was 8).
3. This is format 2. Writers set `version` to the lowest format that holds the effect
   (`EffectDef::format_version`): 2 only with a gradient fill or more than 8 stops. 0.3.x
   readers therefore still open every effect that does not use the new fields, and refuse
   the rest with "needs a newer OpenChroma" instead of "unknown field". Amends ADR-021
   item 4, which bumped the version for every writer. `settings.json` has no such gate: a
   scene that uses a gradient fill makes 0.3.x set the settings file aside on downgrade,
   as any newer field does.
4. Saved gradients live in `settings.json` (`gradients`, at most 48, names at most 32
   characters), global across profiles like device names. They are never part of an
   effect file: an effect carries its own stops.
5. The studio edits every stop list with one bar editor: click the bar to add a colour
   sampled there, drag a marker, right-click to remove (2 stay), pick a marker to set
   Primary, Accent or a fixed colour; ready-made gradients, Reverse, Spread evenly, Save.

Rejected: a separate palette object referenced by name from effects (a shared effect would
depend on the receiver's palettes); per-press state such as cycling through colours in
press order (breaks stateless rendering; random and progress cover the use).

## ADR-029 Installed app: setup, Start, Apps, uninstall

Context: 0.4 shipped as a ZIP. Nothing appeared in Start, Windows Search or Settings > Apps,
there was no uninstaller, and turning on Start with Windows in 0.2 or earlier had written only
an engine Run value, so after 0.3 added the tray, a restart started no tray icon.

Decision:
1. `OpenChroma-Setup-<version>.exe` (crate `setup`) carries the program files as a payload
   (format in `setup/src/payload.rs`, packed by `scripts/package.ps1`), unpacks them to the temp
   folder and runs `OpenChroma.exe --install` from there. All install logic lives in the studio
   (`studio/src/system/install.rs`), so a ZIP copy installs itself the same way (Settings >
   Install OpenChroma).
2. Machine-wide install to `%ProgramFiles%\OpenChroma`: the engine runs with administrator
   rights at sign-in, so its executable must sit where only administrators can write (a
   per-user folder would let any program swap what runs elevated). Start entry in the
   all-users Programs folder, Apps entry under HKLM `...\Uninstall\OpenChroma`.
3. Settings stay per user in `%LOCALAPPDATA%\OpenChroma`. A copy under Program Files never uses
   a `state` folder beside itself (core `storage::find_home`), even when elevated. On install,
   settings are copied from the older copy's folder (task `--home`, tray Run value, an older
   engine Run value's folder, or the installer's own `state`) when the new folder has none.
4. One UAC prompt per install or uninstall: `--install-elevated` copies files (a file in use is
   renamed aside and deleted at the next restart), writes the Apps entry and shortcut, and
   registers the sign-in task; `--uninstall-elevated` restores recorded vendor services,
   removes the task, the shortcut, the Apps entry and the program folder. The uninstaller runs
   from a temp copy of itself. Only the folder from `install_dir()` is ever deleted, never a
   path from the command line.
5. Before copying, running roles are asked to quit through their events, and only roles that
   run are signalled: the events are auto-reset, so a signal nobody consumes would make the
   next process of that role quit at start.
6. Tray visibility: Windows 11 puts new tray icons in the overflow menu. After the installed
   tray first shows its icon, the installer sets `IsPromoted = 1` on its
   `HKCU\Control Panel\NotifyIconSettings` entry only when that value is absent, so a later
   choice by the user stands.
7. The studio repairs sign-in entries at start when the sign-in task points at its folder:
   adds the tray's Run value if missing and removes the redundant engine Run value.
8. Every executable embeds the icon, version information (FileDescription shows in Task
   Manager) and a manifest (`asInvoker`, so installer detection never elevates the setup;
   Common Controls 6 for task dialogs in the studio and setup) through `tools/winres`, which
   writes the `.res` directly: no resource compiler needed.
9. The portable ZIP stays. Neither the setup nor the installer touches the network.
10. Accepted trade-offs: the administrator steps run the installer from the temp folder
    and copy from there (as installers do; a program running as the same user could swap
    files in between). The uninstaller started from Settings > Apps hands off to its temp
    copy and exits at once, so the program folder can go; the temp copy shows the result.
11. Failure handling: settings are migrated after the old copies stopped (a closing studio
    saves pending edits); when the administrator step is declined or fails, the programs that
    were running start again, and the uninstaller removes sign-in entries only after its
    administrator step succeeded and removes nothing when a vendor service it turned off
    cannot be turned back on. A silent update keeps the user's start-up choice.

## ADR-030 Rest on change, tolerate a shared bus, share hardware corrections

Status: accepted (0.6.0).

Context: with Screen sync every worker and the control loop ran at frame rate even over a
still picture. Memory lighting closed and reopened its device on every busy bus, with backoff
up to 30 s of dark or frozen memory. Hardware corrections (components, colour order, part
balance, power limit, device balance) were stored per profile, so switching profiles undid
them.

Decision:
1. **Helpers signal news.** The capture and music helpers set the `grid` and `audio` events only
   when the frame, state or levels changed. The control loop waits on them; its own timeout
   (250 ms) only paces housekeeping and stays below `FRESH_GRID` and `STALE_HEARTBEAT`.
2. **Screen effects are not "animated".** `Program::animated` covers changes with time alone. A
   worker runs while `Smoother::apply` reports the fade as unsettled, then waits for a change;
   the control loop wakes it only when the grid differs.
3. **Pace from the start of a write.** Some devices (Logitech G560) need most of their interval to
   accept a write; pacing from its end halved their rate.
4. **`Device::recovers`.** True only for SMBus memory: every transfer stands alone, so a busy bus
   (up to 10 s) or five failed transfers in a row are retried on the same handle, then the
   whole frame is sent again. HID handles are still dropped after any fault. Unchanged memory
   blocks are sent again every 4 s, which repairs what another program wrote.
5. **Memory discovery is per address**: present, absent, unsure (absent after three looks) or
   busy. A busy bus ends the look, so the control loop never waits for eight addresses.
   Addresses without an answer are asked again (5 s doubling to a minute, 20 times; then on a
   device change or resume). A stick above such an address waits, so names stay stable.
   PawnIO open failures are absent, unavailable (lasting) or transient (tried again).
6. **`Fault::Rejected` is retried** (30 s doubling to 10 min) instead of parked until a rescan.
7. **Corrections belong to the hardware.** `profiles::sync_active` writes them into every
   profile, removals included (the studio drops the entry of a device without settings, so a
   missing entry means no corrections); opening an older file fills gaps from the other
   profiles, the live value first.
   The settings schema is unchanged, so 0.5 still opens the file.
8. **Idle** counts from the last input or the last moment a program kept the display on
   (`SystemExecutionState` has `ES_DISPLAY_REQUIRED`), the same signal Windows uses.
9. `windows`/`windows-sys` stay at 0.62/0.61: 0.101 no longer clears `VARIANT` and `PROPVARIANT`
   on drop and fixes nothing used here.

## ADR-031 Screen colours are filtered per light, on every picture, with a flicker guard

Status: accepted (0.7.0). Replaces the per-write smoothing of the finished frame.
Item 4 is extended by ADR-032: cuts are eased and fluent pulses count as flicker.

Context: Screen sync blended each frame once per device write. With a short smoothing time the
lights copied every step of a low-fps window. Slow devices made it worse: a G560 takes about 14
colours a second, so it showed a random pick of the pictures in between, and content near its
own rate turned into slow, full-size swings that no filter behind the sampling can see.

Decision:
1. **Pictures, not the latest picture.** The engine keeps the last 8 grids with their arrival
   times (`core::screen::Pictures`) as running sums, so the average of any area costs four
   lookups. Every worker feeds all new ones to its own `Follower`.
2. **An exact filter.** Between two pictures a light's target is constant, so both filter stages
   have a closed form. Results do not depend on how often a device looks.
3. **User smoothing is a floor.** The first stage uses at least `smoothing_ms`, always.
4. **The guard** (`Scene::flicker_guard`, default on, stored only when off) adds up to 250 ms per
   stage while one of two things is seen on that light:
   - back and forth: visible steps (over 1.5 levels + 3 %) that turn back on the step before,
     summed with a memory of 500 ms and judged against brightness. The first turn does not
     count, nor does one more than 700 ms after the step before, so opening a window and
     closing it stays quick. Fluent motion turns in steps too small to be visible and adds
     nothing up to about 2 Hz. Faster swells across most of the range count more and more as
     flashing: the deepest lose a third of their depth at 3 Hz, about half at 4 Hz and
     nearly all of it at 5 Hz;
   - low fps: a visible step after a pause of 34 to 700 ms in which the colour stood still, for
     the second time in a row, is bridged by a fade that fits the gap. It fades out itself
     once 700 ms pass without such a step. Steps that arrive in pairs are not recognised.
   The first draft compared path length with net change. It also caught fluent swells and two
   window switches in a row (0.6 s instead of 0.02 s to arrive), found in review.
5. **Look ahead by half a write interval**, because a device holds a colour until its next write.
6. Filtering happens on screen colours before the layers are composed, so on-top layers are not
   blurred. The studio uses the same filter for its preview grid.
7. **Blocks.** ASUS board channels and G560 zones are independent on the wire, so only changed
   ones are sent (`devices::io::Blocks`), each again within 3 s to repair foreign writes and all
   of them after `init`. ASUS keyboard packets count down the keys left in a frame; skipping
   some is untested, so keyboards still get whole frames.

Why not a longer default smoothing: it would slow down everything to fix choppy content only.

Consequence: a real 5 Hz strobe on screen shows as its average colour while the guard is on.
Engine CPU is unchanged within measurement noise.

## ADR-032 HDR pixels are mapped before they are averaged; cuts are eased; pulses are flicker

Status: accepted (0.7.1). Extends ADR-003 (HDR path) and ADR-031 item 4.

Context: with 0.7.0 all lights still flickered on fast colour changes and on HDR content. Two
causes:
- The HDR desktop (FP16 scRGB) was averaged in linear light and mapped to sRGB afterwards. One
  percent of a cell at 10 000 nits lifted a dark cell from 51 to over 150, so every sparkle and
  every step of a dynamic tone mapper in a game became a flash. White was fixed at 160 nits,
  while Windows lets the user set it.
- The guard let single cuts through on purpose, and it judged steps between two pictures. A
  fluent 5 Hz pulse turns in steps too small to see and passed at full depth.

Decision:
1. **Map, then average.** A pixel shader (`engine/src/capture/dxgi/tone.hlsl`) divides each pixel
   by the SDR white level, scales anything brighter down to full brightness with its hue, encodes
   sRGB and averages blocks of 8 x 8; mip levels do the rest. An HDR desktop now gives the same
   colours as an SDR one, and a highlight counts by its area. SDR capture is unchanged.
2. **White from Windows** (`DisplayConfigGetDeviceInfo`, SDR white level), read again every 3 s
   while pictures arrive; 200 nits when Windows does not tell.
3. The compiled shader is checked in, so the engine does not load the shader compiler. After
   editing the source run `cargo test -p chroma-engine compile_tone_shader -- --ignored`. The
   tests run the real path on the software renderer. A device that cannot run it falls back to
   averaging linear light with the right white.
4. **Cuts are eased.** A cut is a step between two pictures that the speed of the light's
   colour just before does not explain, judged against brightness. It adds up to 130 ms per
   stage, which ends by itself within a second: 90 % of a hard cut is there after about 0.3 s.
   Pans and swells have large but expected steps and stay as they are. A first draft also eased
   lights that were far behind their target; easing makes them lag, so it kept itself alive and
   flattened a swell for as long as it lasted (found in review).
5. **Pulses by their swing.** Each channel is followed from turning point to turning point. A
   swing of under 0.25 s that follows another recent one adds a fade that grows with its size.
   At an even 60 pictures a second swells up to 2 Hz keep their range. With fewer or uneven
   pictures big swells near 2 Hz lose up to about a third (24 fps, 220 levels deep: 139 left),
   and a 200-level pan in a quarter of a second trails by about 0.1 s; accepted, because calm
   lights matter more here. From about 4 Hz it is flicker. One flash alone does not count.
6. A failure of the shader pass that is not a lost device turns it off until the capture device
   is made anew, so capture carries on with averaged linear light.

Why not a higher default for Smoothing: it would delay fluent changes as well, and
users who set it low want moving pictures to be quick.

`cargo test -p chroma-engine record_desktop -- --ignored` records the real desktop with the old
and the new mapping side by side. The test process must be per-monitor DPI aware (it sets that
itself), otherwise Windows only hands out the 8-bit picture.
