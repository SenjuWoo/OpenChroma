//! Razer 90-byte feature-report protocol, extended matrix (class 0x0F). The verified
//! Basilisk V3 is a one-row matrix; experimental rows (ADR-024) reuse the same driver
//! with their own transaction id, matrix size and LED id. Notes: docs/protocols/razer.md
//! and docs/protocols/experimental-candidates.md section 1.

use super::io::Io;
use super::{Fault, PartSpec, Protocol, grid_points, vertical_points};
use chroma_core::{Kind, PartInfo, Rgb};
use std::thread;
use std::time::Duration;

/// Report id 0 + 90 report bytes.
pub const REPORT_LEN: usize = 91;
const STATUS: usize = 1;
const TRANSACTION: usize = 2;
const SIZE: usize = 6;
const CLASS: usize = 7;
const COMMAND: usize = 8;
const ARGS: usize = 9;
const CRC: usize = 89;

const STATUS_NEW: u8 = 0x00;
const STATUS_BUSY: u8 = 0x01;
const STATUS_SUCCESS: u8 = 0x02;
const STATUS_FAILURE: u8 = 0x03;
const STATUS_TIMEOUT: u8 = 0x04;
const STATUS_UNSUPPORTED: u8 = 0x05;

/// Standard class 0x00, command 0x82: get serial number (read-only, 22 bytes).
const SERIAL: (u8, u8, u8) = (0x00, 0x82, 0x16);
/// Matrix class 0x0F: 0x02 set extended effect, 0x03 set custom frame row.
const MATRIX: u8 = 0x0f;
const SET_EFFECT: u8 = 0x02;
const SET_FRAME: u8 = 0x03;
/// Storage argument of the effect command: NOSTORE (volatile). VARSTORE (0x01) is never
/// sent.
const NOSTORE: u8 = 0x00;
/// Custom frame effect id.
const CUSTOM_FRAME: u8 = 0x08;
/// Effect arguments: storage 0 (no-store, volatile), LED id, effect 0x08 (custom
/// frame), then 0, 1, 0 as in the reference. Size 6, as verified on the Basilisk V3.
const fn custom_frame_effect(led: u8) -> [u8; 6] {
    [NOSTORE, led, CUSTOM_FRAME, 0x00, 0x01, 0x00]
}
/// Frame row header: two zero bytes, row, first column, last column.
const ROW_HEADER: usize = 5;
/// At most 80 argument bytes per packet, so at most 25 LEDs per frame packet.
const MAX_ARGS: usize = 80;
pub const LEDS_PER_PACKET: usize = (MAX_ARGS - ROW_HEADER) / 3;
const SETTLE: Duration = Duration::from_millis(10);

/// LED ids of the effect command (args[1]). LOGO (0x04) is used by no row yet.
pub const LED_ZERO: u8 = 0x00;
pub const LED_BACKLIGHT: u8 = 0x05;

/// One extended-matrix device: its part, transaction id, matrix size and LED id.
pub struct MatrixLayout {
    /// When `part.points` is empty, a `rows` x `columns` grid is generated (row-major,
    /// the wire order); otherwise the points are the wire order of a one-row matrix.
    pub part: PartSpec,
    pub transaction: u8,
    pub rows: u8,
    pub columns: u8,
    pub led: u8,
}

/// The verified mouse layout is a one-row matrix.
pub type MouseLayout = MatrixLayout;
/// The verified mouse driver is the matrix driver.
pub type Mouse = Matrix;

/// Wire order of the wired Basilisk V3: logo, scroll wheel, then nine underglow LEDs,
/// as (column, row) on a 7 x 8 grid over the mouse body.
const BASILISK_CELLS: [(u8, u8); 11] = [
    (3, 5),
    (3, 1),
    (1, 1),
    (0, 2),
    (0, 3),
    (0, 4),
    (2, 6),
    (4, 6),
    (5, 3),
    (6, 2),
    (6, 1),
];
static BASILISK_POINTS: [[f32; 2]; 11] = grid_points(&BASILISK_CELLS, 7.0, 8.0);

pub static BASILISK_V3: MouseLayout = MouseLayout {
    part: PartSpec {
        key: "mouse",
        name: "Mouse",
        kind: Kind::Mouse,
        home: [0.76, 0.79],
        extent: [0.075, 0.21],
        spread: [0.041, 0.07],
        points: &BASILISK_POINTS,
    },
    transaction: 0x1f,
    rows: 1,
    columns: 11,
    led: LED_ZERO,
};

pub struct Matrix {
    layout: &'static MatrixLayout,
}

impl Matrix {
    pub fn new(layout: &'static MatrixLayout) -> Self {
        Self { layout }
    }

    fn led_count(&self) -> usize {
        usize::from(self.layout.rows) * usize::from(self.layout.columns)
    }

    /// Frame packets per frame.
    fn packets(&self) -> usize {
        usize::from(self.layout.rows) * usize::from(self.layout.columns).div_ceil(LEDS_PER_PACKET)
    }
}

/// Points of a generated matrix part: one row along the long side of the part, or a
/// row-major grid.
fn matrix_points(part: &PartSpec, rows: u8, columns: u8) -> Vec<[f32; 2]> {
    let (rows, columns) = (usize::from(rows), usize::from(columns));
    if rows == 1 && part.extent[1] > part.extent[0] {
        return vertical_points(columns);
    }
    (0..rows)
        .flat_map(|r| {
            (0..columns).map(move |c| {
                [
                    (c as f32 + 0.5) / columns as f32,
                    (r as f32 + 0.5) / rows as f32,
                ]
            })
        })
        .collect()
}

impl Protocol for Matrix {
    fn probe(&mut self, io: &mut dyn Io) -> Result<String, Fault> {
        let (class, command, size) = SERIAL;
        let request = packet(self.layout.transaction, class, command, size, &[]);
        let mut last = "no reply".to_owned();
        let mut busy = false;
        for _ in 0..3 {
            io.feature(&request)?;
            thread::sleep(SETTLE);
            for _ in 0..5 {
                let mut reply = [0u8; REPORT_LEN];
                let n = io.get_feature(&mut reply)?;
                match classify(&reply[..n.min(REPORT_LEN)], class, command) {
                    Reply::Success => {
                        let serial = &reply[ARGS..ARGS + usize::from(size)];
                        let printable = serial
                            .iter()
                            .take_while(|&&b| b != 0)
                            .all(|b| b.is_ascii_graphic() || *b == b' ');
                        return Ok(format!(
                            "serial query answered (status 0x02, {} printable)",
                            if printable { "ASCII" } else { "non-ASCII" }
                        ));
                    }
                    Reply::Busy => {
                        busy = true;
                        last = "device busy".into();
                        thread::sleep(SETTLE);
                    }
                    Reply::Other(why) => {
                        last = why;
                        break;
                    }
                    Reply::Failed(status) => {
                        return Err(Fault::Rejected(format!(
                            "serial query refused (status 0x{status:02x})"
                        )));
                    }
                }
            }
        }
        if busy {
            Err(Fault::Timeout)
        } else {
            Err(Fault::Rejected(last))
        }
    }

    fn assume(&mut self) -> String {
        "dry run: probe skipped".into()
    }

    fn parts(&self) -> Vec<PartInfo> {
        let part = &self.layout.part;
        if part.points.is_empty() {
            vec![PartInfo {
                points: matrix_points(part, self.layout.rows, self.layout.columns),
                ..part.info()
            }]
        } else {
            vec![part.info()]
        }
    }

    fn init(&mut self, io: &mut dyn Io) -> Result<(), Fault> {
        let args = custom_frame_effect(self.layout.led);
        let effect = packet(
            self.layout.transaction,
            MATRIX,
            SET_EFFECT,
            args.len() as u8,
            &args,
        );
        io.feature(&effect)?;
        thread::sleep(SETTLE);
        Ok(())
    }

    fn write(&mut self, io: &mut dyn Io, frame: &[Rgb]) -> Result<(), Fault> {
        // Inventory order equals wire order: row-major, one or more packets per row.
        let frame = &frame[..self.led_count().min(frame.len())];
        let columns = usize::from(self.layout.columns);
        for (row, colors) in frame.chunks(columns).enumerate() {
            for (k, batch) in colors.chunks(LEDS_PER_PACKET).enumerate() {
                let args = row_args(row as u8, (k * LEDS_PER_PACKET) as u8, batch);
                let report = packet(
                    self.layout.transaction,
                    MATRIX,
                    SET_FRAME,
                    args.len() as u8,
                    &args,
                );
                io.feature(&report)?;
            }
        }
        Ok(())
    }

    fn min_interval(&self) -> Duration {
        // 20 ms for a one-packet frame (verified), 4 ms more per further packet.
        Duration::from_millis(20 + 4 * self.packets().saturating_sub(1) as u64)
    }
}

/// Builds a request report: report id 0, status 0, transaction id, data size, class,
/// command, arguments and the XOR checksum over report bytes 3..=88.
pub fn packet(transaction: u8, class: u8, command: u8, size: u8, args: &[u8]) -> [u8; REPORT_LEN] {
    let mut report = [0; REPORT_LEN];
    report[TRANSACTION] = transaction;
    report[SIZE] = size;
    report[CLASS] = class;
    report[COMMAND] = command;
    let n = args.len().min(CRC - ARGS);
    report[ARGS..ARGS + n].copy_from_slice(&args[..n]);
    report[CRC] = crc(&report);
    report
}

pub fn crc(report: &[u8; REPORT_LEN]) -> u8 {
    report[3..CRC].iter().fold(0, |acc, byte| acc ^ byte)
}

/// Custom frame row `row`, columns `first..first + n`, followed by the colours.
pub fn row_args(row: u8, first: u8, colors: &[Rgb]) -> Vec<u8> {
    let last = (usize::from(first) + colors.len()).saturating_sub(1) as u8;
    let mut args = vec![0x00, 0x00, row, first, last];
    for color in colors {
        args.extend_from_slice(color);
    }
    args
}

/// Why a request report may not be sent, or `None` when it is on the allow-list of
/// docs/protocols/experimental-candidates.md 1.7: class 00 command 82 (serial) and 81
/// (firmware read), class 0F command 02 with storage byte 0, class 0F command 03.
/// Everything else (device mode 00:04, poll rate, pairing, DPI, VARSTORE effects,
/// class 03 legacy writes, ...) is refused.
#[cfg(test)]
pub(crate) fn forbidden(report: &[u8]) -> Option<String> {
    if report.len() != REPORT_LEN || report[0] != 0 {
        return Some(format!("not a 90-byte request ({} bytes)", report.len()));
    }
    let (class, command) = (report[CLASS], report[COMMAND]);
    match (class, command) {
        (0x00, 0x82 | 0x81) => None,
        (MATRIX, SET_EFFECT) if report[ARGS] == NOSTORE => None,
        (MATRIX, SET_EFFECT) => Some(format!(
            "effect with storage byte 0x{:02x} (persistent)",
            report[ARGS]
        )),
        // Custom frame rows: the two leading argument bytes are reserved zeros.
        (MATRIX, SET_FRAME) if report[ARGS] == 0 && report[ARGS + 1] == 0 => None,
        (MATRIX, SET_FRAME) => Some("frame with non-zero reserved bytes".into()),
        _ => Some(format!("command {class:02x}:{command:02x} is not allowed")),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Reply {
    Success,
    Busy,
    /// A reply that does not belong to our request (other program, stale data).
    Other(String),
    /// The device answered our request with an error status.
    Failed(u8),
}

fn classify(reply: &[u8], class: u8, command: u8) -> Reply {
    if reply.len() < CRC {
        return Reply::Other(format!("feature report too short ({} bytes)", reply.len()));
    }
    let ours = reply[CLASS] == class && reply[COMMAND] == command;
    match reply[STATUS] {
        STATUS_BUSY => Reply::Busy,
        // Our request echoed but not processed yet.
        STATUS_NEW if ours => Reply::Busy,
        STATUS_SUCCESS if ours => Reply::Success,
        status @ (STATUS_FAILURE | STATUS_TIMEOUT | STATUS_UNSUPPORTED) if ours => {
            Reply::Failed(status)
        }
        status => Reply::Other(format!(
            "unexpected reply (status 0x{status:02x}, command {:02x}:{:02x})",
            reply[CLASS], reply[COMMAND]
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::io::MockIo;

    fn answer(status: u8, class: u8, command: u8) -> Vec<u8> {
        let mut reply = packet(0x1f, class, command, 0x16, b"PM2213H12345678");
        reply[STATUS] = status;
        reply.to_vec()
    }

    #[test]
    fn packets_carry_transaction_size_and_checksum() {
        let packet = packet(0x1f, 0x0f, 0x02, 6, &[0, 0, 8, 0, 1, 0]);
        assert_eq!(packet.len(), 91);
        assert_eq!(packet[0], 0);
        assert_eq!(packet[2], 0x1f);
        assert_eq!(&packet[6..15], &[6, 0x0f, 0x02, 0, 0, 8, 0, 1, 0]);
        assert_eq!(packet[89], 0x02);
        assert_eq!(packet[90], 0);
    }

    #[test]
    fn crc_is_xor_of_bytes_3_to_88() {
        let mut report = [0u8; REPORT_LEN];
        report[2] = 0xff; // transaction id is outside the checksum
        report[3] = 0x01;
        report[88] = 0x10;
        report[89] = 0xee; // checksum slot itself is excluded
        assert_eq!(crc(&report), 0x11);
        let serial = packet(0x1f, 0x00, 0x82, 0x16, &[]);
        assert_eq!(serial[89], 0x16 ^ 0x82);
    }

    #[test]
    fn frame_uses_all_eleven_leds_in_wire_order() {
        let colors: Vec<Rgb> = (0..11).map(|i| [i, 100 + i, 200 + i]).collect();
        let mut mouse = Mouse::new(&BASILISK_V3);
        let mut io = MockIo::new();
        mouse.write(&mut io, &colors).unwrap();
        let sent = io.feature_reports();
        assert_eq!(sent.len(), 1);
        let report = sent[0];
        assert_eq!(&report[6..9], &[38, 0x0f, 0x03]);
        assert_eq!(&report[9..14], &[0, 0, 0, 0, 0x0a]);
        assert_eq!(&report[14..17], &[0, 100, 200], "logo first");
        assert_eq!(&report[44..47], &[10, 110, 210], "last underglow");
        assert_eq!(report[89], crc(report.try_into().unwrap()));
    }

    #[test]
    fn init_selects_volatile_custom_frame_effect() {
        let mut io = MockIo::new();
        Mouse::new(&BASILISK_V3).init(&mut io).unwrap();
        let sent = io.feature_reports();
        assert_eq!(sent.len(), 1);
        assert_eq!(&sent[0][6..15], &[6, 0x0f, 0x02, 0, 0, 8, 0, 1, 0]);
        assert_eq!(sent[0][9], 0, "no-store variable storage");
    }

    #[test]
    fn razer_experimental_rows_never_persist() {
        use crate::devices::{Family, experimental};
        let rows = experimental::rows_of(|f| matches!(f, Family::RazerMatrix(_)));
        assert_eq!(rows.len(), 45);
        for row in rows {
            let Family::RazerMatrix(layout) = row.family else {
                unreachable!()
            };
            let mut reply = packet(layout.transaction, 0x00, 0x82, 0x16, b"XX0000000000000");
            reply[STATUS] = STATUS_SUCCESS;
            let mut protocol = row.family.build();
            let mut io = MockIo::new().with_features([reply.to_vec()]);
            protocol.probe(&mut io).unwrap();
            protocol.init(&mut io).unwrap();
            let leds = usize::from(layout.rows) * usize::from(layout.columns);
            for n in 0..50u8 {
                let frame: Vec<Rgb> = (0..leds).map(|i| [n, i as u8, 0xff]).collect();
                protocol.write(&mut io, &frame).unwrap();
            }
            protocol.release(&mut io);
            assert!(
                io.writes().is_empty(),
                "{}: feature reports only",
                row.model
            );
            let sent = io.feature_reports();
            let per_frame =
                usize::from(layout.rows) * usize::from(layout.columns).div_ceil(LEDS_PER_PACKET);
            assert_eq!(sent.len(), 1 + 1 + 50 * per_frame, "{}", row.model);
            for report in &sent {
                assert_eq!(forbidden(report), None, "{}", row.model);
                assert_eq!(report[TRANSACTION], layout.transaction, "{}", row.model);
                assert_eq!(report[CRC], crc((*report).try_into().unwrap()));
                assert!(usize::from(report[SIZE]) <= MAX_ARGS);
            }
            // Probe: the serial query; init: volatile custom frame on the row's LED id.
            assert_eq!(&sent[0][6..9], &[0x16, 0x00, 0x82]);
            assert_eq!(
                &sent[1][6..15],
                &[6, 0x0f, 0x02, NOSTORE, layout.led, 0x08, 0, 1, 0]
            );
            // The last frame covers every row and column once.
            let last = &sent[sent.len() - per_frame..];
            let mut covered = 0;
            for (k, report) in last.iter().enumerate() {
                let row_index = (k / (per_frame / usize::from(layout.rows))) as u8;
                assert_eq!(report[ARGS + 2], row_index);
                let (first, end) = (report[ARGS + 3], report[ARGS + 4]);
                covered += usize::from(end - first) + 1;
                assert_eq!(
                    usize::from(report[SIZE]),
                    5 + 3 * (usize::from(end - first) + 1)
                );
            }
            assert_eq!(covered, leds, "{}", row.model);
        }
        // The deny-list refuses VARSTORE, the device mode switch and other classes.
        let mut stored = custom_frame_effect(LED_ZERO);
        stored[0] = 0x01;
        assert!(forbidden(&packet(0x1f, MATRIX, SET_EFFECT, 6, &stored)).is_some());
        assert!(forbidden(&packet(0x1f, 0x00, 0x04, 2, &[0x03, 0x00])).is_some());
        assert!(forbidden(&packet(0x1f, 0x00, 0x05, 1, &[0x01])).is_some());
        assert!(forbidden(&packet(0x1f, 0x04, 0x05, 7, &[0x01])).is_some());
        assert!(forbidden(&packet(0x3f, 0x03, 0x0a, 2, &[0x01, 0x05])).is_some());
        assert!(forbidden(&packet(0x1f, 0x0f, 0x04, 3, &[0x01])).is_some());
        assert!(forbidden(&packet(0x1f, 0x00, 0x82, 0x16, &[])).is_none());
        assert!(forbidden(&packet(0x1f, MATRIX, SET_FRAME, 5, &[0x01, 0x00])).is_some());
    }

    #[test]
    fn wide_rows_are_split_at_25_leds() {
        static WIDE: MatrixLayout = MatrixLayout {
            part: PartSpec {
                points: &[],
                ..BASILISK_V3.part
            },
            transaction: 0x3f,
            rows: 2,
            columns: 30,
            led: LED_BACKLIGHT,
        };
        let mut matrix = Matrix::new(&WIDE);
        assert_eq!(matrix.parts()[0].points.len(), 60);
        let mut io = MockIo::new();
        matrix.write(&mut io, &[[7, 8, 9]; 60]).unwrap();
        let sent = io.feature_reports();
        let headers: Vec<&[u8]> = sent.iter().map(|r| &r[ARGS + 2..ARGS + 5]).collect();
        assert_eq!(
            headers,
            vec![&[0, 0, 24][..], &[0, 25, 29], &[1, 0, 24], &[1, 25, 29]]
        );
        assert_eq!(sent[0][SIZE], 80);
        assert_eq!(matrix.min_interval(), Duration::from_millis(32));
        assert_eq!(
            Mouse::new(&BASILISK_V3).min_interval(),
            Duration::from_millis(20)
        );
    }

    #[test]
    fn probe_accepts_serial_reply() {
        let mut io = MockIo::new().with_features([answer(STATUS_SUCCESS, 0x00, 0x82)]);
        let summary = Mouse::new(&BASILISK_V3).probe(&mut io).unwrap();
        assert!(summary.contains("status 0x02"));
        let sent = io.feature_reports();
        assert_eq!(sent.len(), 1, "only the query was sent");
        assert_eq!(&sent[0][6..9], &[0x16, 0x00, 0x82]);
    }

    #[test]
    fn probe_retries_busy_then_succeeds() {
        let mut io = MockIo::new().with_features([
            answer(STATUS_BUSY, 0x00, 0x82),
            answer(STATUS_BUSY, 0x00, 0x82),
            answer(STATUS_SUCCESS, 0x00, 0x82),
        ]);
        assert!(Mouse::new(&BASILISK_V3).probe(&mut io).is_ok());
        assert_eq!(io.feature_reports().len(), 1, "polled, not resent");
    }

    #[test]
    fn probe_rejects_wrong_replies() {
        // Success for somebody else's command, every time.
        let other = answer(STATUS_SUCCESS, 0x0f, 0x03);
        let mut io = MockIo::new().with_features(vec![other; 3]);
        assert!(matches!(
            Mouse::new(&BASILISK_V3).probe(&mut io),
            Err(Fault::Rejected(_))
        ));
        assert_eq!(io.feature_reports().len(), 3, "resent, never a SET command");
        // Explicitly unsupported.
        let mut io = MockIo::new().with_features([answer(STATUS_UNSUPPORTED, 0x00, 0x82)]);
        assert!(matches!(
            Mouse::new(&BASILISK_V3).probe(&mut io),
            Err(Fault::Rejected(_))
        ));
        // Short feature report: wrong collection.
        let mut io = MockIo::new().with_features(vec![vec![0u8; 9]; 3]);
        assert!(matches!(
            Mouse::new(&BASILISK_V3).probe(&mut io),
            Err(Fault::Rejected(_))
        ));
        // Busy forever.
        let busy = answer(STATUS_BUSY, 0x00, 0x82);
        let mut io = MockIo::new().with_features(vec![busy; 15]);
        assert_eq!(Mouse::new(&BASILISK_V3).probe(&mut io), Err(Fault::Timeout));
    }
}
