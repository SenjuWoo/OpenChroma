# ENE DRAM lighting controller (SMBus)

Code: `engine/src/devices/ene_dram.rs` (protocol), `engine/src/devices/smbus.rs` (PawnIO bus).
Decision record: ADR-013.

## Bus

- AMD PIIX4 SMBus through PawnIO `SmbusPIIX4.bin`. `ioctl_identity` reports `PIIX4`, the base
  port and the PCI id. Only port 0 is selected.
- `ioctl_smbus_xfer` input cells are `[address, read(1)/write(0), command, protocol, data...]`.
  Protocols: 0 quick, 1 byte, 2 byte data, 3 word data, 5 block. Block data is packed
  little-endian into u64 cells, length byte first.
- Every transfer holds the `Global\Access_SMBUS.HTP.Method` mutex.
- Refused addresses: 0x10-0x1F, 0x48-0x57 (DDR5 SPD hub, PMIC, thermal sensor), above 0x7F.

## Identification (read-only)

1. Plain read byte at 0x70-0x77.
2. Signature, on each address that answered (discovery stops at the first mismatch):
   `read_byte_data(addr, 0xA0 + i)` returns `i` for i = 0..15. Only these are candidates.
3. Register pointer select: `write_word_data(addr, 0x00, swap_bytes(reg))`, then
   `read_byte_data(addr, 0x81)`.
4. Firmware name: registers 0x1000-0x100F, NUL-terminated (here `AUDA0-E6K5-0101`).
5. Config table at 0x1C00; LED count is byte 0x02 (here 8).

Firmware with direct colours at 0x8100 (allow-list): AUDA0-E6K5-0101, AUMA0-E6K5-0104/0105/0106,
AUMA0-E8K4-0101, DIMM_LED-0102/0103. Anything else is left alone.

## Direct mode (volatile)

| Step | Register | Value |
|---|---|---|
| enter | 0x8020 | 0x01, then 0x80A0 = 0x01 |
| colours | 0x8100 + 3 × LED | R, B, G (block write, command 0x03) |
| leave | 0x8020 | 0x00, then 0x80A0 = 0x01 |

Never written: 0x80A0 = 0xAA (save to flash), 0x80F8/0x80F9 (SMBus address remap).

Block writes: one LED (3 bytes) per block always works. Longer blocks (up to 10 LEDs) are used
only after a near-black pattern written in one block reads back exactly. On this system both
sticks accept a whole-stick block.

## Colour

The controller drives its LEDs linearly. Colours are shaped before sending: the brightest channel
keeps its level and each other channel becomes `peak × (c / peak)^2.2`. Lit channels stay at 1 or
more. Pure colours and greys pass unchanged.

## Cost

Each byte is a bus wait in the driver. A select plus a 24-byte block per stick per frame, at
25 Hz, for two sticks, measured about 1 % of the machine's CPU (16 threads). Static scenes send
nothing after the first frame.
