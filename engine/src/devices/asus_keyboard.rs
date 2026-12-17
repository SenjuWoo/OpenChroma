//! ASUS Aura keyboards with per-key direct packets (ROG Strix Scope II NX).
//! Notes: docs/protocols/asus-keyboard.md.

use super::io::{Io, await_reply, drain};
use super::{Fault, PartSpec, Protocol};
use chroma_core::{Kind, PartInfo, Rgb};
use std::time::Duration;

pub const REPORT_LEN: usize = 65;
/// Keys per direct packet.
const PER_PACKET: usize = 15;
/// Firmware version query: command 0x12, sub-command 0x00 (read-only).
const VERSION_QUERY: [u8; 3] = [0x00, 0x12, 0x00];
const REPLY_TIMEOUT: Duration = Duration::from_millis(300);

pub struct KeyboardLayout {
    pub part: PartSpec,
    /// (controller key address, column, row) in wire order.
    pub keys: &'static [(u8, u8, u8)],
}

pub static SCOPE_II_NX: KeyboardLayout = KeyboardLayout {
    part: PartSpec {
        key: "keys",
        name: "Keyboard",
        kind: Kind::Keyboard,
        home: [0.42, 0.79],
        extent: [0.46, 0.21],
        spread: [0.025, 0.05],
        points: &SCOPE_POINTS,
    },
    keys: &SCOPE_KEYS,
};

static SCOPE_POINTS: [[f32; 2]; 109] = key_points(&SCOPE_KEYS, 21.0, 6.0);

const fn key_points<const N: usize>(
    keys: &[(u8, u8, u8); N],
    columns: f32,
    rows: f32,
) -> [[f32; 2]; N] {
    let mut out = [[0.0; 2]; N];
    let mut i = 0;
    while i < N {
        out[i] = [
            (keys[i].1 as f32 + 0.5) / columns,
            (keys[i].2 as f32 + 0.5) / rows,
        ];
        i += 1;
    }
    out
}

/// Scope II NX controller addresses with their key-grid cells (21 x 6).
const SCOPE_KEYS: [(u8, u8, u8); 109] = [
    (0, 0, 0),
    (24, 1, 0),
    (32, 2, 0),
    (40, 3, 0),
    (48, 4, 0),
    (64, 6, 0),
    (72, 7, 0),
    (80, 8, 0),
    (88, 9, 0),
    (96, 10, 0),
    (104, 11, 0),
    (112, 12, 0),
    (120, 13, 0),
    (128, 14, 0),
    (136, 15, 0),
    (144, 16, 0),
    (160, 17, 0),
    (1, 0, 1),
    (17, 1, 1),
    (25, 2, 1),
    (33, 3, 1),
    (41, 4, 1),
    (49, 5, 1),
    (57, 6, 1),
    (65, 7, 1),
    (73, 8, 1),
    (81, 9, 1),
    (89, 10, 1),
    (97, 11, 1),
    (105, 12, 1),
    (121, 13, 1),
    (129, 14, 1),
    (137, 15, 1),
    (145, 16, 1),
    (153, 17, 1),
    (161, 18, 1),
    (169, 19, 1),
    (177, 20, 1),
    (2, 0, 2),
    (18, 1, 2),
    (26, 2, 2),
    (34, 3, 2),
    (42, 4, 2),
    (50, 5, 2),
    (58, 6, 2),
    (66, 7, 2),
    (74, 8, 2),
    (82, 9, 2),
    (90, 10, 2),
    (98, 11, 2),
    (106, 12, 2),
    (122, 13, 2),
    (130, 14, 2),
    (138, 15, 2),
    (146, 16, 2),
    (154, 17, 2),
    (162, 18, 2),
    (170, 19, 2),
    (178, 20, 2),
    (3, 0, 3),
    (19, 1, 3),
    (27, 2, 3),
    (35, 3, 3),
    (43, 4, 3),
    (51, 5, 3),
    (59, 6, 3),
    (67, 7, 3),
    (75, 8, 3),
    (83, 9, 3),
    (91, 10, 3),
    (99, 11, 3),
    (107, 12, 3),
    (123, 13, 3),
    (155, 17, 3),
    (163, 18, 3),
    (171, 19, 3),
    (4, 0, 4),
    (12, 1, 4),
    (20, 2, 4),
    (28, 3, 4),
    (36, 4, 4),
    (44, 5, 4),
    (52, 6, 4),
    (60, 7, 4),
    (68, 8, 4),
    (76, 9, 4),
    (84, 10, 4),
    (92, 11, 4),
    (124, 13, 4),
    (140, 15, 4),
    (156, 17, 4),
    (164, 18, 4),
    (172, 19, 4),
    (180, 20, 4),
    (5, 0, 5),
    (13, 1, 5),
    (21, 2, 5),
    (45, 5, 5),
    (53, 6, 5),
    (61, 7, 5),
    (77, 10, 5),
    (93, 11, 5),
    (101, 12, 5),
    (125, 13, 5),
    (133, 14, 5),
    (141, 15, 5),
    (149, 16, 5),
    (157, 17, 5),
    (173, 19, 5),
];

pub struct Keyboard {
    layout: &'static KeyboardLayout,
    version: Option<String>,
}

impl Keyboard {
    pub fn new(layout: &'static KeyboardLayout) -> Self {
        Self {
            layout,
            version: None,
        }
    }
}

impl Protocol for Keyboard {
    fn probe(&mut self, io: &mut dyn Io) -> Result<String, Fault> {
        let mut buf = [0u8; REPORT_LEN];
        drain(io, &mut buf)?;
        io.write(&padded(&VERSION_QUERY))?;
        let version = await_reply(io, REPLY_TIMEOUT, parse_version)?
            .ok_or_else(|| Fault::Rejected("no reply to the firmware version query".into()))?;
        self.version = Some(version.clone());
        Ok(format!("firmware version {version}"))
    }

    fn assume(&mut self) -> String {
        "dry run: probe skipped".into()
    }

    fn parts(&self) -> Vec<PartInfo> {
        vec![self.layout.part.info()]
    }

    fn init(&mut self, _io: &mut dyn Io) -> Result<(), Fault> {
        // Direct packets take effect without a mode switch (none is known).
        Ok(())
    }

    fn write(&mut self, io: &mut dyn Io, frame: &[Rgb]) -> Result<(), Fault> {
        // Inventory order equals wire order (the key table order).
        let keys = self.layout.keys;
        let total = keys.len().min(frame.len());
        let mut remaining = total;
        for (addresses, colors) in keys[..total]
            .chunks(PER_PACKET)
            .zip(frame[..total].chunks(PER_PACKET))
        {
            io.write(&direct_packet(remaining, addresses, colors))?;
            remaining -= colors.len();
        }
        Ok(())
    }

    fn min_interval(&self) -> Duration {
        Duration::from_millis(16)
    }

    fn firmware(&self) -> Option<String> {
        self.version.clone()
    }
}

fn padded(bytes: &[u8]) -> [u8; REPORT_LEN] {
    let mut report = [0; REPORT_LEN];
    report[..bytes.len()].copy_from_slice(bytes);
    report
}

/// `00 C0 81 <keys remaining incl. this packet> 00` then (address, R, G, B) per key.
pub fn direct_packet(
    remaining: usize,
    addresses: &[(u8, u8, u8)],
    colors: &[Rgb],
) -> [u8; REPORT_LEN] {
    let mut report = [0; REPORT_LEN];
    report[..5].copy_from_slice(&[0, 0xc0, 0x81, remaining.min(255) as u8, 0]);
    let (slots, _) = report[5..].as_chunks_mut::<4>();
    for ((slot, &(address, _, _)), color) in slots.iter_mut().zip(addresses).zip(colors) {
        *slot = [address, color[0], color[1], color[2]];
    }
    report
}

/// The reply echoes `12 00` (the unnumbered report id is already stripped); the
/// version bytes are at 4..=6, most significant last.
pub fn parse_version(reply: &[u8]) -> Option<String> {
    if reply.len() < 7 || reply[0] != 0x12 || reply[1] != 0x00 {
        return None;
    }
    Some(format!(
        "{:02X}.{:02X}.{:02X}",
        reply[6], reply[5], reply[4]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::io::MockIo;

    #[test]
    fn direct_packet_matches_reference_bytes() {
        let packet = direct_packet(2, &SCOPE_KEYS[..2], &[[12, 13, 14], [15, 16, 17]]);
        assert_eq!(
            &packet[..13],
            &[0, 0xc0, 0x81, 2, 0, 0, 12, 13, 14, 24, 15, 16, 17]
        );
        assert!(packet[13..].iter().all(|&byte| byte == 0));
    }

    #[test]
    fn frame_splits_into_fifteen_key_packets_with_remaining_counts() {
        let frame: Vec<Rgb> = (0..109).map(|i| [i as u8, 0, 0]).collect();
        let mut keyboard = Keyboard::new(&SCOPE_II_NX);
        let mut io = MockIo::new();
        keyboard.write(&mut io, &frame).unwrap();
        let writes = io.writes();
        assert_eq!(writes.len(), 8);
        let remaining: Vec<u8> = writes.iter().map(|p| p[3]).collect();
        assert_eq!(remaining, vec![109, 94, 79, 64, 49, 34, 19, 4]);
        assert!(writes.iter().all(|p| p.len() == 65));
        let last = writes[7];
        assert_eq!(last[5], SCOPE_KEYS[105].0);
        assert_eq!(last[6], 105);
        assert!(last[21..].iter().all(|&b| b == 0), "4 keys only");
    }

    #[test]
    fn key_table_is_unique_and_on_grid() {
        let mut addresses = SCOPE_KEYS.map(|key| key.0);
        addresses.sort_unstable();
        assert!(addresses.windows(2).all(|pair| pair[0] != pair[1]));
        assert!(SCOPE_KEYS.iter().all(|&(_, x, y)| x < 21 && y < 6));
    }

    #[test]
    fn probe_reads_version_and_ignores_other_reports() {
        let mut io = MockIo::new()
            .with_reads([vec![0x12, 0x00, 0, 0, 9, 9, 9]]) // stale reply, drained
            .with_replies([vec![
                vec![0xc0, 0x81, 0, 0, 0, 0, 0],
                vec![0x12, 0x00, 0x00, 0x00, 0x05, 0x01, 0x02, 0x00],
            ]]);
        let mut keyboard = Keyboard::new(&SCOPE_II_NX);
        let summary = keyboard.probe(&mut io).unwrap();
        assert_eq!(summary, "firmware version 02.01.05");
        let writes = io.writes();
        assert_eq!(writes.len(), 1);
        assert_eq!(&writes[0][..3], &[0x00, 0x12, 0x00]);
        assert!(writes[0][3..].iter().all(|&b| b == 0));
    }

    #[test]
    fn probe_rejects_without_matching_reply() {
        let mut io = MockIo::new().with_replies([vec![vec![0x12, 0x01, 0, 0, 1, 2, 3]]]);
        let mut keyboard = Keyboard::new(&SCOPE_II_NX);
        assert!(matches!(keyboard.probe(&mut io), Err(Fault::Rejected(_))));
        assert_eq!(io.writes().len(), 1, "no lighting packet after rejection");
    }
}
