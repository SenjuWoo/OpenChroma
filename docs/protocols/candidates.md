# Candidates (not in the active descriptor table)

## ASUS ROG monitor, 0B05:1CBC

Not attached to the test hardware, so nothing about it can be verified; removed from the active table
(ADR-005). What the previous `hid.rs` assumed, kept here for a future bring-up:

- interface 1, usage page 0xFF72, usage 0x00A1 (same report family as the Aura mainboard
  controller, report id 0xEC, 65 bytes);
- mode: `EC 35 00 00 00 FF 00 00 01`, then frames `EC 40 84 00 03` + 3 RGB triplets
  (three LEDs on direct channel 4);
- layout: three LEDs left, centre, right.

Before it can be added: positive identification with a read-only query (the Aura `EC 82`
firmware string or `EC B0` config table are the obvious first tries), and confirmation of the
mode packet's trailing `01`.

## DDR5 memory, the test machine's NVIDIA card

Out of v0.1.0 (ADR-012): both need SMBus/I2C access and neither has been positively identified
as having addressable lighting.
