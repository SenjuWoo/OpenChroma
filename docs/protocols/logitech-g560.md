# Logitech G560 speakers (046D:0A78)

Implementation: `engine/src/devices/logitech.rs`. Status: probe verified live 2026-12-16;
lighting packets not yet sent by OpenChroma (owner bring-up).

## Endpoint

USB interface 2 (`MI_02`) has three top-level collections: consumer control, telephony and a
vendor collection with usage page 0xFF43, usage 0x0202. Only the vendor collection is used. It
carries HID++ "long" reports: report id 0x11, 20 bytes including the id. Device index is 0xFF
(the speakers are attached directly, not through a receiver).

## Read-only probe (HID++ 2.0 root feature)

The root feature always sits at feature index 0.

| Request (20 bytes, zero padded) | Meaning |
|---|---|
| `11 FF 00 1D 00 00 <mark>` | root function 1 (`getProtocolVersion`), software id 0xD, ping byte `<mark>` |
| `11 FF 00 0D 80 70` | root function 0 (`getFeature`) for feature id 0x8070 |

Replies we accept:

- Ping: `1x FF 00 1D <major> <minor> <mark>`. The echoed mark separates our reply from other
  programs' traffic (G HUB talks on the same collection, and every open handle receives every
  input report). Major must be at least 2.
- HID++ 2.0 error: `1x FF FF 00 1D <code>` -> rejected.
- HID++ 1.0 error: `10 FF 8F 00 1D <code>` -> rejected (a 1.0 device cannot run the 2.0
  lighting call).
- getFeature: `11 FF 00 0D <index> <type> <version>`; index 0 means the feature is absent. This
  lookup is informational only; the lighting call keeps the descriptor's index.

No reply within 500 ms -> `Rejected`. Queued input is drained before the ping so a stale
report cannot satisfy it.

Live result on the test hardware: `HID++ 4.2; 0x8070 at index 4`. So the lighting packets below call
feature 0x8070 (colour LED effects) at index 4, function 3, which matches the reference.

Sources for the request/response format: the HID++ 2.0 root feature definition (feature
0x0000: function 0 getFeature, function 1 getProtocolVersion with an echoed ping byte) as
implemented by Solaar (`logitech_receiver/base.py`, `ping`) and used by OpenRGB's HID++ 2.0
Logitech controller for devices on usage page 0xFF43, which its detector comments list as
including the G560.

## Lighting

One packet per zone, 20 bytes:

```
11 FF 04 3E <zone> 01 R G B 02 00 ... 00
```

`04` is the feature index (0x8070), `3E` is function 3 (set zone effect) with software id
0xE, `01` selects the fixed-colour effect, the trailing `02` is a constant the reference sends.
The firmware needs about 15 ms between two packets, so a full frame (4 zones) takes about
45 ms; `min_interval` is 64 ms (about 16 Hz).

There is no direct-mode switch: every packet is a complete volatile effect. `init` sends
nothing and there is no release sequence.

## Zones and inventory order

Inventory (the order of `write`'s frame): part `left` = [front, rear], part `right` =
[front, rear]. Wire zones (from the reference's left/right and upper/lower assignment):

| zone | light |
|---|---|
| 0 | left, front |
| 1 | right, front |
| 2 | left, rear (wall-facing) |
| 3 | right, rear (wall-facing) |

**Verify in bring-up**: the physical mapping of zones 0-3 has not been observed by us. If it
is wrong, only `G560.zones` in `logitech.rs` changes.
