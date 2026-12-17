# ASUS ROG Strix Scope II NX (0B05:1AB3)

Implementation: `engine/src/devices/asus_keyboard.rs`. Status: probe verified live
2026-12-16; direct packets not yet sent by OpenChroma (owner bring-up).

## Endpoint

Interface 1 (`MI_01`), single vendor collection, usage page 0xFF00, usage 0x0001. Reports are
unnumbered: 65 bytes passed to hidapi with a leading 0, 64 bytes on the wire. Input reports
arrive without the leading 0 (hidapi strips it on Windows).

## Read-only probe: firmware version

Request `00 12 00` + zero padding (65 bytes). The keyboard answers with an input report that
echoes `12 00`; the version is bytes 4..=6 read most-significant-last and printed as
`b6.b5.b4`. Queued input is drained first; reports that do not echo `12 00` are ignored; no
answer in 300 ms -> `Rejected`.

Live result on the test hardware: `01.00.13`.

Source: OpenRGB's ASUS Aura keyboard controller uses the same `12 00` query as its version
read for the Scope II family and parses the same byte positions. The reference plugin's
wireless variant sends the same command class (0x12) for status and version reads.

## Direct mode

No mode switch is known; the reference streams per-key packets without one. `init` sends
nothing. Whether the keyboard falls back to its stored effect by itself when packets stop is
not known (verify in bring-up); a power cycle restores it. No release sequence: the
reference's "hardware mode" shutdown sends an effect plus `50 55`, which is a save/commit,
and we never send it.

## Frame

Up to 15 keys per packet:

```
00 C0 81 <n> 00  (addr R G B) x up to 15  zero padding to 65 bytes
```

`<n>` is the number of keys still to be sent including this packet (109, 94, 79, ..., 4 for
the full keyboard), as the reference does. A full frame is 8 packets; `min_interval` 16 ms.

The key table (`SCOPE_KEYS`) lists the controller address of each key with its cell on a
21 x 6 grid. Inventory order equals the table order, which is the wire order.

## Never sent

`50 55` (save mode) and the `51 2C` hardware-effect commands.
