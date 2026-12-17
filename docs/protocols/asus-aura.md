# ASUS Aura USB mainboard controller (0B05:19AF, ROG STRIX B850-F)

Implementation: `engine/src/devices/asus_aura.rs`. Status: probe verified live 2026-12-16;
effect and direct packets not yet sent by OpenChroma (owner bring-up).

## Endpoint

Interface 2 (`MI_02`), vendor collection usage page 0xFF72, usage 0x00A1. Every report uses
report id 0xEC and is 65 bytes including the id, in both directions.

## Read-only probe

1. Firmware string: `EC 82` -> reply `EC 02` + 16 ASCII bytes (NUL padded). Optional; used to
   pick the effect channel numbering and per-board overrides.
2. Configuration table: `EC B0` -> reply `EC 30`, the table starts at reply byte 4. Required;
   no reply in 300 ms -> `Rejected`.

Queued input is drained before each query.

Fields we read (reply offsets; table offset = reply offset - 4):

| reply byte | table byte | meaning |
|---|---|---|
| 6 | 0x02 | number of addressable (ARGB) channels |
| 31 | 0x1B | LEDs on the mainboard channel (onboard + 12 V headers) |
| 33 | 0x1D | number of 12 V RGB headers (one LED each, after the onboard LEDs) |

Rule (as OpenRGB): if the header count exceeds the LED total, the header count is ignored.
More than 8 ARGB channels is treated as a malformed reply (`Rejected`).

Live result on the test hardware: firmware `AULA3-AR32-0309`, table
`1e9f03010000783c00010000783c00010000783c00000000000000020504...`: 3 ARGB channels, 2 LEDs on
the mainboard channel, header count 4 (> 2, so ignored). Topology: 2 onboard LEDs, no 12 V
headers, 3 ARGB channels. The table rows at 0x06/0x0C/0x12 hold 0x78 = 120, which looks like
the per-channel LED limit and matches the 120 LED clamp.

The reference plugin carries a board-name override for this board claiming 2 onboard LEDs +
2 12 V headers. ASUS's specification for the ROG STRIX B850-F GAMING WIFI lists 3 Addressable
Gen 2 headers and no 12 V RGB header, which agrees with the table, so the override is not
applied. Per-board overrides exist as a hook (`AuraLayout.overrides`, matched on the firmware
string prefix) and are empty.

## Channels

Two numberings:

- Direct channel (frame packets): the mainboard LEDs are channel 4; ARGB header i is channel
  i (0-based).
- Effect channel (mode packets): firmware whose string starts with `AULA3-AR32` numbers ARGB
  headers 0..n-1 and puts the mainboard at n (OpenRGB). Other firmware puts the mainboard at 0
  and ARGB headers at 1..n. A board without mainboard LEDs numbers ARGB from 0.

This board reports `AULA3-AR32`, so effect channels are ARGB 0, 1, 2 and mainboard 3. The
reference plugin instead switches every channel 0..=n to direct and so does not tell which
numbering is right. **Verify in bring-up**: if the onboard LEDs do not follow the frame after
`init`, set `numbering: Numbering::MainboardFirst` in `STRIX_B850_F`.

## Direct mode (init)

- Optional `EC 52 53 00 01` (both reference implementations send it before direct mode;
  OpenRGB names it "Gen1"; meaning and persistence not established). Behind
  `AuraLayout.gen1_init`. On for the ROG STRIX B850-F since 0.3.0: its Gen 2 ARGB headers
  stayed dark with direct frames alone. Off for experimental boards.
- `EC 35 <effect channel> 00 00 FF` for the mainboard and for every ARGB channel whose strip
  length is above 0. 0xFF is the direct effect; the 4th byte (0) means "not a shutdown
  effect". Channels with length 0 keep their firmware effect; when a length is set later the
  mode packet is sent before that channel's first frame.

No commit/save command is ever sent, so nothing is stored in the controller. No release
sequence is known.

## Frame

`EC 40 <flags> <start> <count>` + `count` RGB triplets, at most 20 LEDs per packet. `flags` is
the direct channel, with 0x80 set on the last packet of the channel (apply). Order per frame:
mainboard channel (onboard LEDs then 12 V headers), then each ARGB channel with a non-zero
length. `min_interval` 16 ms.

## Parts

| part key | content | LEDs |
|---|---|---|
| `onboard` | onboard LEDs (omitted when the table reports none) | table |
| `rgb1`..`rgbN` | 12 V headers, one LED each (none on this board) | 1 |
| `argb1`..`argbN` | ARGB headers, adjustable, vertical strip | `DeviceSettings.strip_lengths["argbK"]`, default 0, clamped to 120 |

A zero-length ARGB part stays in the inventory with no points.
