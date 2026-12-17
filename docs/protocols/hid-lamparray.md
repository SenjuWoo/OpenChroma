# HID LampArray (usage page 0x59): driver facts

Research for ADR-023. Tags: [ref] Microsoft reference firmware and descriptor, [ms] Microsoft
docs, [3p] third-party host code, [unv] unverified.

## 1. Reports

Reference descriptor: github.com/microsoft/ArduinoHidForWindows,
`src/LampArrayReportDescriptor.h`. Usage IDs: HID Usage Tables 1.4, chapter 26. In the
reference all six reports are Feature reports, with IDs 1 to 6. Real devices may use other
IDs or split collections, so a driver must parse the descriptor. Fields are little-endian.
Every buffer is the report size plus one, and byte 0 holds the report ID.

| ID (ref) | Usage | Payload |
|---|---|---|
| 1 | 0x02 LampArrayAttributes | LampCount u16 (0x03); BoundingBox W/H/D u32 µm (0x04-0x06); LampArrayKind u32 (0x07); MinUpdateInterval u32 µs (0x08) |
| 2 | 0x20 LampAttributesRequest | LampId u16 (0x21) |
| 3 | 0x22 LampAttributesResponse | LampId u16; Position X/Y/Z u32 µm (0x23-0x25); UpdateLatency u32 µs (0x27); LampPurposes u32 (0x26); Red/Green/Blue/Intensity LevelCount u8 (0x28-0x2B); IsProgrammable u8 (0x2C); InputBinding u8 (0x2D) |
| 4 | 0x50 LampMultiUpdate | LampCount u8; LampUpdateFlags u8 (0x55); N x LampId u16; N x {R,G,B,I} u8 (0x51-0x54); N = 8 in the reference |
| 5 | 0x60 LampRangeUpdate | LampUpdateFlags u8; LampIdStart u16 (0x61); LampIdEnd u16 (0x62); one {R,G,B,I} |
| 6 | 0x70 LampArrayControl | AutonomousMode u8 (0x71), logical range 0..1 |

**Lamp attributes [ref]**
- After each response read, the firmware moves LampId to the next lamp and wraps to 0.
- An out-of-range request resets it to 0.
- A host checks the LampId in every response. On a mismatch it requests that lamp again.

**Multi update**
- Take the number of slots from the descriptor; do not hard-code 8.
- Slots beyond LampCount are ignored.
- LampUpdateFlags bit 0 is LampUpdateComplete. Set it on the last report of a frame only.

**Range update**
- The range is inclusive.
- The reference ignores the report if start is greater than end.

**Fixed lamps**
- A lamp with IsProgrammable 0 has a fixed colour; skip it.

## 2. AutonomousMode

- **Default:** 1, autonomous at power-on [ref; the spec text is unv].
- **Values:** 0 means the host drives the lamps. 1 means the firmware runs its own effects.
- **Updates in autonomous mode:** the firmware stores them but does not show them. Write 0 before the first update.
- **Absent field:** the device has no autonomous mode.
- **Stale readback** [3p, Linux driver review]:
  - Reading the field returns the last value written.
  - Some devices report 0 after hibernate yet ignore updates.
  - Toggling 1 and then 0 fixes them.
  - The keepalive therefore re-sends 0.

## 3. Channel values

- **Level counts:** each LevelCount is the number of distinct levels. A fixed-colour lamp reports 0 [ms].
- **Channel bytes:** channels are u8. Clamp each to the descriptor's logical maximum.
- **Small counts:**
  - With a count of 255 or more, send the value as is.
  - With a smaller count, scale to 0..count-1.
  - With a count of 2, the channel is off/on [unv: the spec wording].
- **Intensity:**
  - Usage 0x54 can be missing; some Razer keyboards have none [3p]. Write it only when it is present.
  - Full brightness is the intensity maximum.
- **Zero counts:** a programmable lamp that reports a zero level count is refused, because Linux crashed dividing by it.

## 4. Enums

**LampArrayKind** (u32) [ms]. Unknown values are kept as Generic.
- 0 Undefined
- 1 Keyboard
- 2 Mouse
- 3 GameController
- 4 Peripheral
- 5 Scene
- 6 Notification
- 7 Chassis
- 8 Wearable
- 9 Furniture
- 10 Art
- 11 Headset
- 12 Microphone
- 13 Speaker

**LampPurposes** (bitmask) [ms]:
- 1 Control
- 2 Accent
- 4 Branding
- 8 Status
- 16 Illumination
- 32 Presentation

## 5. hidapi 2.6.6 on Windows

- **Report descriptor:**
  - `get_report_descriptor(&mut [u8])` exists.
  - Both backends rebuild the descriptor from Windows preparsed data.
  - Item order follows bit position, so the result may not match the device byte for byte.
  - A buffer that is too short is silently truncated. Use 4096 bytes and treat a full buffer as suspect.
- **Feature reports:**
  - Both backends support them.
  - `send_feature_report` takes the report ID in byte 0 and the full length.
  - For `get_feature_report`, set byte 0 to the ID first. The data starts at byte 1.
- **Opening:**
  - Devices open with `FILE_SHARE_READ | FILE_SHARE_WRITE`.
  - If that fails, the open falls back to query-only access, which still allows feature reports.

## 6. Windows Dynamic Lighting

- **Who drives a device [ms]:**
  - Windows drives LampArray devices through the same reports.
  - The foreground app gets control first.
  - Ambient (background) controllers are ranked in Settings.
  - A device that no app controls runs autonomously.
- **Vendor advice:** Razer advises turning Dynamic Lighting off when Chroma is in use.
- **Open questions** [unv: needs a hardware test with the toggle on and off]:
  - Whether Windows opens the collection exclusively.
  - Whether Windows writes AutonomousMode back.
- **Driver behaviour until then:**
  - Keep the 2 s keepalive.
  - Report a conflict when updates stop applying or the open fails.

## 7. Bounds

- **LampCount:** a u16 with no spec maximum.
  - Devices seen: 70 lamps on a compact keyboard, about 100 on full-size keyboards.
  - The 2,048 cap is our own choice.
- **MinUpdateInterval:**
  - In microseconds and can be 0.
  - Clamped to 16 ms..1 s.
- **Positions:** in micrometres, with the origin at the front-top-left corner.

## Driver checklist

1. Open the 0x59/0x01 collection and read its descriptor.
2. Map each usage to its report ID, bit offset, size and logical range.
   - Refuse the device if a required usage is missing.
   - Treat intensity as optional.
3. Read the attributes. Refuse 0 lamps, or more lamps than the cap.
4. For each lamp, send a request and read the response.
   - Check the LampId.
   - Skip fixed lamps.
   - Refuse zero level counts.
5. Write AutonomousMode 0 before any update, and again in each keepalive.
6. Send multi updates in descriptor-sized batches, with Complete set on the last.
   - When all lamps share one colour, use a range update.
7. Respect MinUpdateInterval, and scale channels to the level counts.
8. On release, write AutonomousMode 1. After resume, toggle 1 and then 0.

## Corrections found while implementing (D1)

Checked against the reference descriptor bytes, re-typed as test data in
`engine/src/devices/lamparray/descriptor.rs`:
- **Response order:** UpdateLatency (0x27) comes before LampPurposes (0x26). The table above
  now shows this order.
- **Inherited sizes:** the LampCount and LampUpdateFlags of the multi update, the range
  update's flags and AutonomousMode all inherit ReportSize 8 from the previous report.
  AutonomousMode is a whole byte with logical range 0..1, not one bit plus padding. Other
  devices may declare it as one bit; the driver writes whatever size the descriptor gives.
- **Constant fields:** the attributes report declares its fields Constant (`B1 03`) with usages.
  A Constant main item that carries usages is a read-only value, not padding. hidapi's
  rebuilt descriptor keeps the original main-item flags, so this survives on Windows.
- **Lengths with the id byte:** 23, 3, 29, 51, 10 and 2 bytes for reports 1 to 6.
- **Feature read buffer:** hidapi's `get_feature_report` passes the buffer straight to the
  IOCTL. `send_feature_report` pads to the collection's longest feature report. The driver
  therefore reads into a buffer of the longest feature report of the collection.

## Implementation (D1)

Code: `engine/src/devices/lamparray/{descriptor.rs, mod.rs}`; matching in
`engine/src/devices/mod.rs`. Tests run on `MockIo` only. No firmware LampArray device has been
driven yet.

**Descriptor parser**
- Handles short items, with long items skipped, and the global state with push and pop.
- Reads report ids, report size and count, usage pages, 16-bit and 32-bit extended usages,
  usage ranges, and the logical minimum and maximum. A one-byte `25 FF` with a minimum of 0 is
  read as 255.
- Only fields inside the 0x59/0x01 application collection count. A variable main item gives
  slot i usage i, and the last usage repeats for the remaining slots.
- Each report takes its role from the innermost page-0x59 collection (0x02, 0x20, 0x22, 0x50,
  0x60, 0x70). Fields outside any such collection are classified by their usages.
- For each usage the map records the report id, type, every bit offset, size, count and
  logical range.
- **Required usages:**
  - 0x02 with 0x03-0x08;
  - 0x20 with 0x21;
  - 0x22 with 0x21;
  - 0x50 with 0x03, 0x55, 0x21 and 0x51-0x53;
  - 0x60 with 0x55, 0x61, 0x62 and 0x51-0x53;
  - 0x70 with 0x71.
- **Defaults for the response report:** apart from the LampId, its fields may be missing.
  Missing positions and purposes read as 0, missing level counts as 256 (send as is), and a
  missing IsProgrammable as 1.
- **Intensity:** 0x54 is optional and is written only when both update reports carry it.
- **Report types:** attributes and response must be Feature reports. The other four may be
  Feature (set_feature) or Output (write).
- **Batch:** the smallest of the LampId slots, the colour channel slots and the multi-update
  LampCount logical maximum.
- **Refusals:** a descriptor that fills the 4096-byte buffer is refused as possibly truncated.
  So is a field wider than 32 bits, and a report longer than 8 KiB.

**Probe (reads only, plus attribute-request selectors)**
1. Reads the report descriptor and then the attributes report.
2. Refuses 0 lamps or more than 2,048.
3. Sends one request for lamp 0, then reads one response per lamp. On a LampId mismatch it
   re-requests that lamp, up to 3 reads in total, then refuses the device.
4. Skips fixed lamps. Refuses a programmable lamp with a zero red, green or blue level count,
   or a zero intensity level count when intensity is present. Refuses a device with no
   programmable lamp.

**Init, frames, keepalive and release**
- **Init:** AutonomousMode 0. The 1-then-0 toggle after resume is not sent, because it would
  flash the firmware effect. Every init (after open and after resume) writes 0.
- **Frames:**
  - Channels are scaled per lamp. From 255 levels up the value is sent as is; below that it is
    mapped onto 0..count-1. The result is clamped to the field's logical range.
  - Intensity is the intensity maximum for the lamp's count.
  - When every lamp's scaled value is the same and the programmable LampIds are contiguous,
    one range update is sent with LampUpdateComplete set.
  - Otherwise multi updates in batches. LampUpdateComplete is set on the last report only, and
    unused slots are zero.
- **Keepalive:** a frame is preceded by AutonomousMode 0 when the last control write is 2 s
  old or more. The runtime writes a frame at least every 2 s.
- **Release:** AutonomousMode 1.
- **Frame interval:** MinUpdateInterval, clamped to 16 ms..1 s.

**Layout**
- One part, `lamps`, with one point per programmable lamp in LampId order.
- **Positions:** x is divided by the box width. y is divided by the box height, or by the
  depth when the height is 0 [unv: which axis keyboards use for rows]. When every lamp has
  the same position, the lamps are laid out in a row.
- **Extent:** the box in millimetres at the keyboard's scale. The Scope II NX, about 436 mm
  wide, is 0.46 canvas widths, so one canvas width is about 948 mm and one canvas height is
  about 533 mm (16:9). With no box at all the extent is 0.1 x 0.1.
- **Kind:**
  - 1 Keyboard
  - 2 Mouse
  - 7 Chassis, shown as Motherboard, because the inventory has no chassis kind
  - 11 Headset
  - 13 Speaker
  - anything else Generic
- **Identity:**
  - Name: the HID product string, or `LampArray VID:PID` when there is none.
  - Vendor: the manufacturer string.
  - Key: `lamparray-<vid>-<pid>#<4 hex>`, using the same instance hash as every other device.
- **Dry run:** opens nothing and assumes the reference descriptor with 8 lamps in a row.

**Scan**
- Any collection with usage page 0x59 and usage 0x01 matches, for any VID and PID.
- When an active descriptor row (verified, or experimental with the switch on) has the same
  VID and PID, the LampArray collection is not offered, so the native driver alone drives the
  device.
- `openchroma-engine --probe` first lists every page-0x59 collection from enumeration alone,
  without opening any device. Each is shown as handled by the native driver, a LampArray
  candidate with its key, or not a LampArray top-level collection.
- On this PC the G560's `HID_DEVICE_SYSTEM_VHF` node (046D:0A78, 0x59/0x01) is listed as
  handled by the native driver.

## Sources

- https://learn.microsoft.com/en-us/windows-hardware/design/component-guidelines/dynamic-lighting-devices
- https://learn.microsoft.com/en-us/windows/apps/develop/devices-sensors/lighting-dynamic-lamparray
- https://learn.microsoft.com/en-us/uwp/api/windows.devices.lights.lamparraykind
- https://learn.microsoft.com/en-us/uwp/api/windows.devices.lights.lamppurposes
- https://github.com/microsoft/ArduinoHidForWindows (MIT): the reference descriptor and firmware
- https://docs.rs/crate/hidapi/2.6.6/source/src/hidapi.rs and `src/windows_native/`
- https://github.com/libusb/hidapi/blob/master/windows/hid.c
- HID Usage Tables 1.4, chapter 26 (usb.org)
