# Experimental candidates (ADR-024, PLAN R2)

Status: research, with the rows D2 implemented in section 7. This project has verified none of these on hardware. Every row restates facts from the public sources in section 6. "unverified" means no source we read establishes it.

Rule for all families:
- Identify the device read-only and positively first.
- Then send volatile commands only.
- Then check every packet against an allow-list of (class, command) pairs.

The forbidden lists below are what a test must prove never appears on the wire.

Source keys:

| Key | Source |
|---|---|
| ORD | OpenRGB `RazerDevices.cpp` |
| ORP | OpenRGB `RazerDevices.h` (PID defines) |
| ORI | OpenRGB `RazerControllerDetect.cpp` (interface and usage) |
| OZK | openrazer daemon `keyboards.py` |
| OZM | openrazer daemon `mouse.py` |
| OZP | openrazer daemon `mouse_mat.py` |
| OZA | openrazer daemon `accessory.py` |
| OZT | openrazer driver transaction ids |
| OZC | openrazer `razerchromacommon.c` and `razercommon.h` |

## 1. Razer 90-byte feature-report family (VID 1532)

### 1.1 Shared facts

**Report layout**
- The report layout, status codes and extended-matrix packets are the ones in `razer.md`.

**Extended matrix (class 0x0F)** [OZC]
- Effect: command 0x02 with arguments `[storage, led_id, effect]`.
- Custom frame effect: id 0x08. openrazer uses size 0x0C.
- Our verified Basilisk V3 packet uses size 6. Do not copy openrazer's size without checking.
- Frame row: command 0x03 with arguments `[0, 0, row, first_col, last_col, RGB...]`.
- At most 80 argument bytes per packet, so at most 25 LEDs per packet.
- The frame command has no storage argument.

**Legacy matrix (class 0x03)** [OZC]
- Custom frame effect: command 0x0A.
- Frame row: command 0x0B with size 0x46, frame id fixed at 0xFF, and arguments `[0xFF, row, first, last, RGB...]`.
- Linear devices use command 0x0C, one row per frame.
- The argument layout for effect selection is unverified on hardware. The storage byte must be 0.

**Storage** [OZC `razercommon.h`]
- NOSTORE is 0x00 and VARSTORE is 0x01.
- We only ever send 0.

**LED id column**
- Values: Z = 0x00 (zero LED), BL = 0x05 (backlight), LOGO = 0x04 [OZC].
- The value goes in args[1] of the effect command.
- Our Basilisk V3 uses Z (verified).

**Open i/UP/U column**
- Means interface number / usage page / usage, as OpenRGB opens the device [ORI]. "-" means OpenRGB filters on usage only.
- Our V3 evidence: only the consumer collection (3/0C/01) is reachable without trouble.
- Rows that OpenRGB opens through a mouse collection (x/01/02) or a keyboard collection (x/01/06) are unverified on Windows. They may need a zero-access handle, or may fail.

**TID column**
- Written "OR / OZ" where OpenRGB and openrazer disagree. A conflict means using neither value without proof on hardware.
- When there is a conflict, ship OpenRGB's value only if the read-only serial probe is accepted with it.
- Treat status 0x05 as Rejected, and never retry with other ids.

**Size column**
- Rows x columns, from OpenRGB / openrazer.

**Wired rows only**
- Receiver and Bluetooth paths are unverified, so wireless twins are not listed.

### 1.2 Mice (class 0x0F)

| Model | PID | Open i/UP/U | TID (OR / OZ) | Rows x cols (OR / OZ) | LED |
|---|---|---|---|---|---|
| Basilisk V3 35K | 00CB | 3/0C/01 | 1F | 1x11 / 1x13 (conflict) | Z |
| Basilisk V3 Pro (wired) | 00AA | 0/01/02 | 1F | 1x13 | Z |
| Basilisk V3 Pro 35K (wired) | 00CC | 0/01/02 | 1F | 1x13 | Z |
| Basilisk V3 X HyperSpeed | 00B9 | 0/01/02 | 1F | 1x1 / none | Z |
| Basilisk Ultimate (wired) | 0086 | 0/01/02 | 1F | 1x14 | Z |
| Basilisk V2 | 0085 | 0/01/02 | 3F / 1F (conflict) | 1x2 | BL |
| Basilisk | 0064 | 0/01/02 | 3F | 1x2 | BL |
| Cobra Pro (wired) | 00AF | 0/01/02 | 1F | 1x11 / none | Z |
| Cobra | 00A3 | 0/01/02 | 1F / FF (conflict) | 1x1 / none | BL |
| DeathAdder V2 | 0084 | 0/01/02 | 1F / 3F (conflict) | 1x2 / 1x1 | Z |
| DeathAdder V2 Pro (wired) | 007C | 0/01/02 | 3F | 1x1 | BL |
| DeathAdder V2 Mini | 008C | 0/01/02 | 1F / 3F (conflict) | 1x1 | Z |
| DeathAdder Elite | 005C | 0/01/02 | 3F | 1x2 | Z |
| Viper Ultimate (wired) | 007A | 0/01/02 | 3F / FF (conflict) | 1x1 | BL |
| Viper Mini | 008A | 0/01/02 | 3F / FF (conflict) | 1x1 | LOGO |
| Viper 8KHz | 0091 | 0/01/02 | 1F / FF (conflict) | 1x1 / none | BL |
| Naga Pro (wired) | 008F | 0/01/02 | 1F | 1x3 | BL |
| Mamba Elite | 006C | 0/01/02 | 1F | 1x20 | Z |
| Lancehead 2019 (wired) | 0070 | 0/01/02 | 3F | 1x16 | BL |

Sources: ORD, ORI, OZM, OZT. Naga V2 Pro and Basilisk Mobile are left out because openrazer drives them through device-specific helpers.

### 1.3 Keyboards and keypads (class 0x0F)

| Model | PID | Open i/UP/U | TID (OR / OZ) | Rows x cols (OR / OZ) | LED |
|---|---|---|---|---|---|
| BlackWidow V3 | 024E | 3/0C/01 | 3F | 6x22 | BL |
| BlackWidow V3 TKL | 0A24 | 2/01/02 | 3F | 6x18 | BL |
| BlackWidow V3 Pro (wired) | 025A | 2/01/02 | 3F | 6x22 | BL |
| BlackWidow V3 Mini (wired) | 0258 | 3/0C/01 | 1F | 5x16 | BL |
| BlackWidow V4 | 0287 | 3/01/00 (fw < 1.5) or 3/0C/01 | 1F | 8x23 | BL |
| BlackWidow V4 Pro | 028D | 3/01/00 (fw < 1.5) or 3/0C/01 | 1F | 8x23 | BL |
| BlackWidow V4 X | 0293 | 2/01/02 | 1F | 6x22 | BL |
| BlackWidow V4 75% | 02A5 | 3/01/00 | 1F | 6x18 / 6x16 (conflict) | BL |
| BlackWidow V4 TKL (wired) | 02D7 | 3/0C/01 | 1F | 6x18 | BL |
| BlackWidow V4 Low Profile TKL (wired) | 02D4 | 3/0C/01 | 1F | 6x18 | BL |
| BlackWidow Elite | 0228 | 2/01/02 | 1F | 6x22 | BL |
| BlackWidow 2019 | 0241 | 2/01/02 | 1F / 3F (conflict) | 6x22 | BL |
| Huntsman | 0227 | 2/01/02 | 3F | 6x22 | BL |
| Huntsman Elite | 0226 | 2/01/02 | 3F | 9x22 | BL |
| Huntsman Tournament Edition | 0243 | 2/01/02 | 3F | 6x18 | BL |
| Huntsman Mini | 0257 | 2/01/02 | 3F | 5x15 | BL |
| Huntsman Mini Analog | 0282 | 3/0C/01 | 1F | 5x15 | BL |
| Huntsman V2 | 026C | 3/0C/01 | 3F / 1F (conflict) | 6x22 | BL |
| Huntsman V2 TKL | 026B | 3/0C/01 | 3F / 1F (conflict) | 6x17 / 6x18 (conflict) | BL |
| Huntsman V2 Analog | 0266 | 3/0C/01 | 3F / 1F (conflict) | 9x22 / 8x22 (conflict) | BL |
| Huntsman V3 Pro | 02A6 | 3/0C/01 | 3F / 1F (conflict) | 6x22 | BL |
| Huntsman V3 Pro TKL | 02A7 | 3/0C/01 | 3F / 1F (conflict) | 6x19 / 6x22 (conflict) | BL |
| Cynosa Chroma | 022A | 2/01/02 | 3F | 6x22 | BL |
| Cynosa V2 | 025E | 2/01/02 | 1F | 6x22 | BL |
| Ornata Chroma | 021E | 2/01/02 | 3F | 6x22 | BL |
| Ornata Chroma V2 | 025D | 2/01/02 | 1F / 3F and 1F | 6x22 | BL |
| DeathStalker V2 | 0295 | 3/0C/01 | 1F / 3F and 1F | 6x22 | BL |
| DeathStalker V2 Pro TKL (wired) | 0298 | 3/0C/01 | 1F | 6x17 | Z |
| DeathStalker V2 Pro (wired) | 0292 | 3/0C/01 | 9F / 3F and 1F (conflict) | 6x22 | Z |
| Tartarus V2 (keypad) | 022B | 2/01/02 | 1F | 4x6 | Z |
| Tartarus Pro (keypad) | 0244 | 2/01/02 | 1F | 1x21 | Z |

Sources: ORD, ORI, OZK, OZT.

### 1.4 Mousepads (class 0x0F, opened at 0/01/02)

| Model | PID | TID | Rows x cols (OR / OZ) | LED |
|---|---|---|---|---|
| Firefly V2 | 0C04 | 3F | 1x19 | Z |
| Firefly V2 Pro | 0C08 | 1F | 1x17 | Z |
| Firefly Hyperflux | 0068 | 3F | 1x14 / 1x17 (conflict) | Z |
| Goliathus Chroma | 0C01 | 3F | 1x1 | Z |
| Goliathus Extended | 0C02 | 3F | 1x1 | Z |
| Goliathus Chroma 3XL | 0C06 | 1F | 1x1 | Z |
| Strider Chroma | 0C05 | 3F | 1x19 | Z |

Sources: ORD, ORI, ORP, OZP. The first Firefly (0C00) is a class 0x03 linear device; see 1.6.

### 1.5 Stands, docks and accessories (class 0x0F)

| Model | PID | Open i/UP/U | TID | Rows x cols (OR / OZ) | LED |
|---|---|---|---|---|---|
| Base Station Chroma | 0F08 | 0/01/02 | 3F | 1x15 | Z |
| Base Station V2 Chroma | 0F20 | 0/01/02 | 1F | 1x8 | Z |
| Mouse Dock Chroma | 007E | 0/01/02 | 3F | 1x1 | BL |
| Mouse Dock Pro | 00A4 | 0/01/02 | FF | 1x9 / 1x8 (conflict) | Z |
| Mouse Dock V2 Pro | 00F1 | 3/0C/01 | FF | 1x8 | Z |
| Mouse Bungee V3 Chroma | 0F1D | 0/01/02 | 1F | 1x8 | Z |
| Charging Pad Chroma | 0F26 | 0/0C/01 | 1F | 1x10 | Z |
| Laptop Stand Chroma | 0F0D | 0/01/02 | 1F | 1x15 / 1x16 (conflict) | Z |
| Laptop Stand Chroma V2 | 0F2B | 0/01/02 | 1F | 1x15 | Z |
| Thunderbolt 4 Dock Chroma | 0F21 | -/0C/01 | 3F | 1x12 | BL |
| Thunderbolt 5 Dock Chroma | 0F52 | -/0C/01 | 3F | 1x12 | BL |

Sources: ORD, ORI, ORP, OZA.

PID 0F21 is also defined in OpenRGB as the Kraken Kitty Black Edition. Identify the device by name or serial first.

Left out:
- The Chroma Addressable RGB Controller, which needs a second 320-byte interface.
- The Kraken family.

### 1.6 Legacy class 0x03 devices (later batch)

- **Standard matrix, 3F, 6x22, interface 2/01/02:**
  - BlackWidow Chroma 0203
  - BlackWidow Chroma V2 0221
  - BlackWidow Chroma TE 0209
  - BlackWidow Overwatch 0211
  - BlackWidow X Chroma 0216
  - BlackWidow X Chroma TE 021A
- **Linear:**
  - DeathStalker Chroma 0204 (1x12)
  - Mamba 2015 wired 0044 and Mamba TE 0046 (3F)
  - Diamondback 004C (1x21)
  - Naga Chroma 0053 (1x3)
  - Firefly 0C00 (1x15)
- **Standard matrix, 1x3, 3F:** Naga Hex V2 0050.
- **Custom, 1F:** DeathAdder Chroma 0043.
- **Blade laptops:** standard matrix 6x16. The transaction id is unresolved: 3F in OpenRGB, FF in openrazer.

### 1.7 Forbidden Razer opcodes

The allow-list is:
- class 00 command 82 (serial);
- class 00 command 81 (firmware read);
- class 0F command 02 with storage byte 0;
- class 0F command 03 (frames).

Everything else is forbidden, in particular:
- class 00 command 04, the device mode switch (ADR-005);
- class 00 commands 05 and 40 (poll rate);
- class 00 commands 46, 41 and 42 (pairing);
- class 03 commands 00 to 04, and class 0F commands 02 and 04 with a storage byte other than 0;
- every write in class 04 (DPI), class 02 (key and scroll settings) and class 07 (power and dock);
- class 0E command 04.

No source we read documents firmware-update, factory-reset or onboard-profile opcodes. They are excluded only by the allow-list.

## 2. ASUS Aura USB (report id 0xEC, 65 bytes)

**Mainboard class**
- `EC 82` reads the firmware string.
- `EC B0` reads the config table; its reply `EC 30` carries 60 bytes from reply byte 4.
- Config-table offsets:
  - 0x02: addressable header count.
  - 0x1B: mainboard LEDs.
  - 0x1D: 12 V header count. Ignore it if it is above the LED total.
- Channel order depends on the firmware string:
  - `AULA3-AR32` puts the ARGB headers first and the mainboard at n.
  - Any other string puts the mainboard at 0 and the ARGB headers at 1..n.
- Direct mode:
  - The mainboard is direct channel 4.
  - ARGB header i is direct channel i.
  - Each `EC 40` packet carries 20 LEDs. Flag 0x80 marks the last packet; flag 0x10 marks an LED index above 255.

**Addressable / Terminal class** (older controllers)
- Table offset 0x02 gives the channel count.
- The effect packet is `EC 3B <ch> 00 <mode> R G B`, with opcode 0x3B, not 0x35.
- Direct mode there is unverified.

**Modes**
- Direct mode is 0xFF. Effects are 0x00 to 0x13.

| PID | OpenRGB class | Notes | Status |
|---|---|---|---|
| 18F3 | Mainboard 1 | X570 era; table fields beyond those above are undocumented | unverified |
| 1939 | Mainboard 2 | generation unknown | unverified |
| 19AF | Mainboard 3 | firmware AULA3-AR32; per-channel limit 120 | verified here |
| 1AA6 | Mainboard 4 | | unverified |
| 1BED | Mainboard 5 | | unverified |
| 1B29 | ROG Strix LC III (mainboard class) | AIO cooler; channel numbering untested | unverified, high risk |
| 1867, 1872, 18A3, 18A5 | Addressable 1 to 4 | older class, opcode 0x3B | unverified |
| 1889 | ROG Aura Terminal | addressable class | unverified |

OpenRGB defines monitor PIDs for this vendor but does not register them for this controller; they are out of scope.

### 2.1 Forbidden Aura opcodes

The allow-list is:
- `EC 82`;
- `EC B0`;
- `EC 35 <ch> 00 00 <mode>`;
- `EC 40`.

Never send:
- `EC 3F 55` (commit);
- any `EC 35` or `EC 36` with the shutdown flag set;
- `EC 36` effect-colour packets;
- `EC 3B` until that class is verified;
- `EC 52 53 00 01`.

## 3. Logitech HID++ 2.0 RGB

**Feature lookup**
- The root feature (0x0000, function 0) gives each feature's index on the device.

**Feature 0x8070, colorLedEffects**
- Functions:
  - fn0 getInfo
  - fn1 getZoneInfo
  - fn2 getZoneEffectInfo
  - fn3 setZoneEffect `(zone, effect, params[10], persistence)`
  - fn4 / fn5 get / set NV config
  - fn6 / fn15 LED bin info
  - fn7 / fn8 software control
  - fn9 getEffectSettings
  - fn10 clearEffectSettings
  - fn11 setCyclingDirection
  - fn12 current colour
  - fn13 synchronise
  - fn14 getZoneEffect
- The persistence byte is index 12 of the 16-byte payload:
  - 0: RAM only.
  - 1: RAM and EEPROM.
  - 2: EEPROM only.
- Static-colour params are R, G, B, then a ramp byte (2 means no ramp).

**Feature 0x8071, rgbEffects**
- Functions:
  - fn0 info
  - fn1 setRgbClusterEffect `(cluster, effect, params[10], flags)`
  - fn2 multi-LED pattern
  - fn3 NV config (boot and shutdown effects)
  - fn4 LED bin info
  - fn5 software control
  - fn6 sync correction
  - fn7 power config
  - fn8 power mode
  - fn9 shutdown
- The flags byte:
  - Bit 0 (value 1): volatile.
  - Bit 1 (value 2): stored in EEPROM.
  - Bits 2-3: power-mode target.
- Effects need a software-control claim first, `[1, control, events]`.
  - Sources disagree on the bytes: OpenGHub sends control 3 with events 5 or 7 depending on the device; OpenRGB sends 3/6, then 3/5. This is unresolved.
  - A claim also stops the device's own idle dimming.

**Same value, opposite meanings**
- On 0x8070, a trailing byte of 1 means RAM plus EEPROM. On 0x8071, a flags value of 1 means volatile.

**Device index**
- Wired devices answer on device index 0xFF.
- Receivers (046D:C539, C547, C53A) use indexes 1 to 6 and long reports (report id 0x11).

| Model | PID | Feature | Volatile call | Status |
|---|---|---|---|---|
| G560 speakers | 0A78 | 0x8070 at index 4 | fn3 with persistence 0 | verified probe here |
| G810 | unverified | 0x8070 | fn3 with persistence 0 | PID unverified |
| G915 (wired) | C33E | 0x8071, 0x8081 per key | fn1 with flags 1 after a claim | unverified |
| G915 TKL (wired) | C343 | unverified | unverified | unverified |
| G815 | C33F | unverified | unverified | unverified |
| G502 X PLUS | C095 | 0x8071 | fn1 with flags 1 | unverified |
| G515 | C355 | 0x8071 | fn1 with flags 1 | unverified |
| G203 Lightsync | C092, C09D | unverified | unverified | unverified |
| G Pro Wireless (wired) | C088 | unverified | unverified | unverified |
| G502 HERO | C08B | unverified | unverified | unverified |
| G502 Lightspeed (wired) | C08D | unverified | unverified | unverified |

Where the feature id is unverified, decide at runtime from the root feature lookup. Devices on the Centurion transport (usage page 0xFFA0) are a different protocol and are left out.

### 3.1 Forbidden Logitech features and functions

The allow-list is:
- root fn0 and fn1;
- 0x0003 reads;
- 0x8070 read functions (fn0-2, fn4, fn6, fn7, fn9, fn12, fn14), plus fn3 with persistence 0 and fn8 software control;
- 0x8071 reads, plus fn1 with flags exactly 0x01 and fn5 claim and release.

Never send:
- **0x8070:** fn3 with persistence 1 or 2; fn5; fn10; fn11; fn13; fn15.
- **0x8071:** fn1 with bit 1 set; fn2; fn3 set; fn4 set; fn6; fn7; fn8; fn9.
- **Profiles:** 0x8100 onboard profiles and 0x8101 profile management.
- **DFU and firmware:** 0x00C0 to 0x00C3, 0x00D0, 0x00D1, and 0x1F1F writes.
- **Reset and pairing:** 0x1802 reset, 0x1E00 hidden features, 0x1500 force pairing, 0x1814 change host.
- **Settings whose persistence is unverified:** 0x8040 brightness, 0x1981 to 0x1983, 0x8060 report rate, 0x1B00 to 0x1B05, 0x8010, 0x8090, 0x1B30 and 0x1300.
- **HID++ 1.0:** register writes.

## 4. PawnIO i801 (Intel SMBus) module

- **Release:**
  - namazso/PawnIO.Modules release 0.2.12, published 2026-11-17.
  - Release zip: `release_0_2_12.zip`, 83,556 bytes, SHA-256 09698897ce19b92f1043a2e322cfcf0b1fe823e0b576971b178a65244fb0af9d.
- **Module file:**
  - `SmbusI801.bin`, built from `SmbusI801.p`.
  - Its own SHA-256 is not yet recorded. Unpack the zip and hash the file before shipping it.
- **Licence:** LGPL-2.1-or-later.
- **ioctls:**
  - `ioctl_identity`
  - `ioctl_clock_freq` (100 kHz only)
  - `ioctl_write_protection`
  - `ioctl_smbus_xfer` (quick, byte, byte data, word data, process call, block, block process call, I2C block)
- **Limits:**
  - x64 only.
  - It probes Intel SMBus controllers on PCI 00:1f.4, 00:1f.3, 00:1f.1 and 80:1f.4, and needs a memory-mapped BAR.
  - Addresses 0 to 0x7F.
  - Block writes of 1 to 32 bytes.
  - 80 ms timeouts.
- **No address allow-list inside the module.** The host must refuse SPD, PMIC and thermal addresses itself (ADR-013), and should hold the shared SMBus mutex around transfers.

## 5. Open questions (need hardware or a download)

1. The Razer transaction id for each model marked "conflict".
2. Whether Windows allows feature reports on mouse and keyboard collections.
3. The Logitech feature id for each model marked "unverified", and the claim bytes for 0x8071.
4. The ASUS generations of 18F3, 1939, 1AA6, 1BED and 1B29, and the addressable class.
5. The SHA-256 and signature of `SmbusI801.bin`.

## 6. Sources (facts only, rewritten in our own words)

- **openrazer** (GPL-2.0), https://github.com/openrazer/openrazer:
  - daemon `hardware/{keyboards,mouse,mouse_mat,accessory}.py`;
  - driver `razermouse_driver.c`, `razerkbd_driver.c`, `razerchromacommon.c`, `razercommon.h`.
- **OpenRGB** (GPL-2.0-or-later), https://gitlab.com/CalcProgrammer1/OpenRGB:
  - `Controllers/RazerController/*`;
  - `Controllers/AsusAuraUSBController/*`;
  - `Controllers/LogitechController/*`;
  - issues 1390, 3693 and 3929.
- **Solaar** (GPL-2.0), https://github.com/pwr-Solaar/Solaar: `lib/logitech_receiver/*`.
- **openlogi.org feature pages** (no licence stated; secondary source):
  - https://openlogi.org/hidpp/features/x8070-color-led-effects
  - https://openlogi.org/hidpp/features/x8071-rgb-effects
- **Reports** (facts only):
  - https://github.com/NahuelGenchi/lares/issues/23
  - https://github.com/Slyvan25/OpenGHub/pull/2
- **PawnIO.Modules** (LGPL-2.1), https://github.com/namazso/PawnIO.Modules, release 0.2.12.

## 7. What D2 implemented (0.3.0)

Rows live in `engine/src/devices/experimental.rs`, a second table after the verified one. They are matched only while "Experimental devices" is on. Verified rows are looked up first, and no experimental row shares a VID:PID with a verified row. Every device shows the experimental badge (`DeviceInfo.experimental`). None of these rows has been tried on hardware.

### 7.1 Implemented: 55 rows

**Razer: 45 rows** (`Family::RazerMatrix`, the Basilisk V3 driver with transaction id, rows x columns and LED id per row)
- 11 mice: 00AA, 00CC, 00B9, 0086, 0064, 00AF, 007C, 005C, 008F, 006C, 0070.
- 21 keyboards and keypads: 024E, 0A24, 025A, 0258, 0287, 028D, 0293, 02D7, 02D4, 0228, 0227, 0226, 0243, 0257, 0282, 022A, 025E, 021E, 0298, 022B, 0244.
- 6 mouse mats: 0C04, 0C08, 0C01, 0C02, 0C06, 0C05.
- 7 stands and docks: 0F08, 0F20, 007E, 00F1, 0F1D, 0F26, 0F2B.

The packets per device are:
- Probe: the serial query (00:82) with the row's transaction id. Only a status-0x02 reply is accepted, and the driver never retries with another id.
- Init: `0F:02`, size 6, `[00 (NOSTORE), LED id, 08, 00, 01, 00]`.
- Frame: `0F:03` per row, `[00 00 row first last RGB...]`, at most 25 LEDs per packet.
- Release: nothing.

Two values come from OpenRGB alone:
- Where openrazer has no matrix ("1xN / none"), we use OpenRGB's size.
- BlackWidow V4 and V4 Pro use the 3/0C/01 collection (firmware 1.5 and later). The 3/01/00 path for older firmware is not matched.

**ASUS Aura USB: 4 rows** (`Family::AsusAura` with the new `asus_aura::MAINBOARD` layout)
- PIDs: 18F3, 1939, 1AA6, 1BED, all mainboard class.
- Packets are the same as the verified 19AF:
  - `EC 82` and `EC B0` queries;
  - `EC 35 <ch> 00 00 FF`;
  - `EC 40` frames.
- The topology always comes from the config table. `EC 52 53 00 01` stays off.

**Logitech HID++ 2.0 wired: 6 rows** (`Family::LogitechColorLed`, new driver `logitech::ColorLed`)
- Devices: G502 HERO C08B, G502 Lightspeed wired C08D, G Pro Wireless wired C088, G203 Lightsync C092 and C09D, G915 TKL wired C343.
- Probe, all reads:
  1. Ping; HID++ 2.0 or later is required.
  2. Root lookup of 0x8070. If the feature is absent, the device is rejected.
  3. fn0 getInfo, for the zone count.
  4. fn1 getZoneInfo for each zone.
  5. fn2 getZoneEffectInfo until the zone's FixedColor effect (id 0x0001) is found.
- Zones without FixedColor are not driven. A device with no such zone is rejected.
- Frame: fn3 setZoneEffect `(zone, fixed-colour effect index, R G B 02, persistence 0)`, 15 ms apart.
- No software-control claim, no 0x8071, no release.
- Where this section says the feature id is unverified, the runtime lookup decides, as section 3 asks. The G915 TKL is likely to be rejected if it has only 0x8071.

### 7.2 Facts added during D2, from sources already listed in section 6

Section 2 and the Logitech table in section 3 had no HID selector, and section 3 had no byte layout for the 0x8070 read functions. These were read from the listed sources and are restated here:

- **ASUS** (OpenRGB `AsusAuraUSBControllerDetect.cpp`):
  - 18F3, 1939, 1AA6 and 1BED are registered on VID:PID alone; only 19AF names page 0xFF72 / usage 0x00A1.
  - So these rows match any interface with a vendor-defined usage page (0xFF00-0xFFFF), any usage. That uses the `ANY_INTERFACE` / `ANY_VENDOR_PAGE` selector, which only experimental rows use.
  - Input, consumer and LampArray collections are never matched.
- **Logitech** (OpenRGB `LogitechControllerDetect.cpp`), as interface / usage page / usage:

  | Model | Selector |
  |---|---|
  | G502 HERO C08B | 1/FF00/0002 |
  | G502 Lightspeed wired C08D | any/FF00/0002 (OpenRGB gives no interface) |
  | G Pro Wireless wired C088 | 2/FF00/0002 |
  | G203 Lightsync C092 and C09D | 1/FF00/0002 |
  | G915 TKL wired C343 | 2/FF00/0002 |

  OpenRGB's comment calls FF00/0002 "the standard HID++ long report" collection.
- **0x8070 read functions** (openlogi feature page):
  - getInfo reply: byte 0 is the zone count.
  - getZoneInfo reply: byte 0 echoes the zone; byte 3 is the effect count.
  - getZoneEffectInfo reply: bytes 0 and 1 echo the zone and effect index; bytes 2-3 are the effect id (big-endian), and FixedColor is 1.
  - setZoneEffect takes the effect index, not the id.

### 7.3 Left out, and why

**Razer: transaction-id or size conflict** (section 1.1 says use neither value without proof on hardware)
- Basilisk V3 35K 00CB (size)
- Basilisk V2 0085
- Cobra 00A3
- DeathAdder V2 0084
- DeathAdder V2 Mini 008C
- Viper Ultimate 007A
- Viper Mini 008A
- Viper 8KHz 0091
- BlackWidow V4 75% 02A5 (size)
- BlackWidow 2019 0241
- Huntsman V2 026C
- Huntsman V2 TKL 026B
- Huntsman V2 Analog 0266
- Huntsman V3 Pro 02A6
- Huntsman V3 Pro TKL 02A7
- DeathStalker V2 Pro 0292
- Firefly Hyperflux 0068 (size)
- Mouse Dock Pro 00A4 (size)
- Laptop Stand Chroma 0F0D (size)

**Razer: ambiguous transaction id**
- Ornata Chroma V2 025D and DeathStalker V2 0295 list "1F / 3F and 1F". The source does not say which id openrazer uses for the matrix commands, so they are treated as unresolved.

**Razer: interface not sourced**
- Thunderbolt 4 Dock Chroma 0F21: "-" in the table. Its PID is also the Kraken Kitty Black Edition, so identifying it needs the product name.
- Thunderbolt 5 Dock Chroma 0F52: "-" in the table.

**Razer: other**
- Legacy class 0x03 devices (1.6) and Blade laptops: a different command set. The effect layout there is unverified on hardware.
- Naga V2 Pro, Basilisk Mobile, Chroma Addressable RGB Controller, Kraken: left out by section 1.

**ASUS**
- ROG Strix LC III 1B29: listed as "unverified, high risk", with untested channel numbering.
- Addressable class 1867, 1872, 18A3, 18A5 and Aura Terminal 1889: their effect opcode `EC 3B` is on the never-send list until that class is verified, and their direct mode is unverified.
- Monitor PIDs: out of scope (section 2).

**Logitech**
- G810: PID unverified.
- G815 C33F: OpenRGB names interface 1 and page FF43 but no usage, so the selector is incomplete.
- G915 wired C33E, G502 X PLUS C095 and G515 C355: 0x8071 only. Its software-control claim bytes are unresolved (section 3), and ADR-024 item 3 limits this family to 0x8070.
- Receivers and Bluetooth: unverified paths.
- Centurion devices: a different protocol.

### 7.4 Tests (MockIo)

Each family has a deny-list built from its forbidden list in 1.7, 2.1 or 3.1. A test runs every experimental row through probe, init, many frames and release, and checks every packet against that list:
- Razer: `razer_experimental_rows_never_persist`. The deny-list is an allow-list of 00:82, 00:81, 0F:02 with storage 0, and 0F:03.
- ASUS: `asus_experimental_rows_never_commit`. It runs three firmware strings and turns strips on and off mid-run.
- Logitech: `logitech_experimental_rows_are_volatile`. It allows root fn0/fn1, 0x8070 reads, and fn3 only with persistence 0.

Each deny-list is also tested against the known save, commit and mode-switch packets.

The switch is covered by:
- `razer_rows_hidden_unless_enabled`, `asus_rows_hidden_unless_enabled` and `logitech_rows_hidden_unless_enabled`;
- `experimental_rows_never_shadow_verified_rows`.

Verified devices keep their packets byte for byte. Their existing tests are unchanged.
