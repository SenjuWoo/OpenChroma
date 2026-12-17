# Razer Basilisk V3 (1532:0099, wired)

Implementation: `engine/src/devices/razer.rs`. Status: probe verified live 2026-12-16;
effect and frame packets not yet sent by OpenChroma (owner bring-up).

## Endpoint

Interface 3 (`MI_03`) has a single top-level collection, consumer control (usage page 0x000C,
usage 0x0001). Windows does not hold it exclusively, and it accepts 90-byte feature reports:
the live probe got a status-0x02 answer through it. Interfaces 0 to 2 carry the mouse and
keyboard input collections, which the system opens exclusively; we never select them.

## Report layout

All traffic is feature reports: report id 0 followed by 90 bytes (91 bytes passed to hidapi).

| byte | content |
|---|---|
| 0 | report id 0 |
| 1 | status (request: 0; reply: see below) |
| 2 | transaction id, 0x1F for this model |
| 3-4 | remaining packets (0) |
| 5 | protocol type (0) |
| 6 | argument size |
| 7 | command class |
| 8 | command id |
| 9..88 | arguments |
| 89 | XOR of bytes 3..=88 |
| 90 | reserved (0) |

Reply status: 0x00 new (not processed yet), 0x01 busy, 0x02 success, 0x03 failure,
0x04 timeout, 0x05 not supported.

A command is a SET_FEATURE; its answer is read with a GET_FEATURE on the same report id.
`send_feature_report` in hidapi is a synchronous `HidD_SetFeature` with no timeout.

## Read-only probe

Get serial number: class 0x00, command 0x82, size 0x16, no arguments. After about 10 ms a
GET_FEATURE is read. Accepted only with status 0x02 and class/command echoed as 00/82.
Status 0x01 (or 0x00 with our command echoed) is polled again every 10 ms, up to 5 times; a
reply that belongs to another command (another program sharing the device) causes a resend,
up to 3 times. Failure/timeout/unsupported for our command -> `Rejected`; busy throughout ->
`Timeout`. A reply shorter than 89 bytes means the collection does not carry these reports
-> `Rejected`. The serial itself is not logged.

## Direct mode (init)

Class 0x0F command 0x02 (extended matrix effect), size 6, arguments
`00 00 08 00 01 00`: storage 0 = no-store (volatile), LED id 0, effect 0x08 = custom frame.
Then about 10 ms of settle time.

## Frame

Class 0x0F command 0x03 (set custom frame row), size 38, arguments
`00 00 00 00 0A` (row 0, first column 0, last column 10) followed by 11 RGB triplets.
`min_interval` is 20 ms.

Wire order of the 11 LEDs: logo, scroll wheel, then nine underglow LEDs around the body. The
inventory order is the same as the wire order.

## Never sent

- Device mode changes (class 0x00 command 0x04). Switching the mouse to driver/software mode
  would take DPI stages and buttons away from the onboard profile.
- Anything with a non-zero storage argument (variable store / onboard profile writes).

There is no release sequence: the custom frame is volatile and the firmware effect returns
after a power cycle.
