//! I/O seam between protocol families and the HID transport (ADR-005).
//!
//! Protocols only ever see [`Io`]. [`HidIo`] talks to real hardware through hidapi;
//! [`MockIo`] records packets and replays scripted replies for unit tests and for
//! `IoMode::DryRun`, where every outgoing packet is printed as `DRY <key> <hex>` on
//! stderr instead of being sent.

use super::Fault;
use chroma_core::Rgb;
use hidapi::{HidApi, HidDevice, HidError};
use std::collections::VecDeque;
use std::ffi::CStr;
use std::fmt::Write as _;
use std::time::{Duration, Instant};

/// Transport operations a protocol family may use.
pub trait Io: Send {
    /// Sends one output report (first byte is the report id, 0 when unnumbered).
    fn write(&mut self, report: &[u8]) -> Result<(), Fault>;
    /// Sends one feature report (first byte is the report id).
    fn feature(&mut self, report: &[u8]) -> Result<(), Fault>;
    /// Reads one feature report into `buf` (`buf[0]` holds the report id on entry).
    /// Returns the number of valid bytes including the report id.
    fn get_feature(&mut self, buf: &mut [u8]) -> Result<usize, Fault>;
    /// Reads one input report, waiting at most `timeout`. Returns 0 when nothing
    /// arrived in time. Unnumbered reports arrive without the leading 0 byte.
    fn read_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, Fault>;
    /// Copies the collection's HID report descriptor into `buf` and returns its length.
    /// On Windows it is rebuilt from the preparsed data, and a descriptor longer than
    /// `buf` is cut short silently, so callers pass [`DESCRIPTOR_BUF`] bytes and treat a
    /// full buffer as suspect.
    fn report_descriptor(&mut self, buf: &mut [u8]) -> Result<usize, Fault>;
}

/// Buffer size for [`Io::report_descriptor`].
pub const DESCRIPTOR_BUF: usize = 4096;

/// Discards queued input reports so a following query only sees its own reply.
pub fn drain(io: &mut dyn Io, buf: &mut [u8]) -> Result<(), Fault> {
    for _ in 0..64 {
        if io.read_timeout(buf, Duration::ZERO)? == 0 {
            break;
        }
    }
    Ok(())
}

/// Reads input reports until `parse` recognises one or `timeout` passes. Unrelated
/// reports (other programs' traffic, notifications) are skipped. A read that returns
/// nothing means the remaining time elapsed.
pub fn await_reply<T>(
    io: &mut dyn Io,
    timeout: Duration,
    mut parse: impl FnMut(&[u8]) -> Option<T>,
) -> Result<Option<T>, Fault> {
    let deadline = std::time::Instant::now() + timeout;
    let mut buf = [0u8; 128];
    for _ in 0..256 {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let n = io.read_timeout(&mut buf, remaining)?;
        if n == 0 {
            break;
        }
        if let Some(found) = parse(&buf[..n]) {
            return Ok(Some(found));
        }
    }
    Ok(None)
}

/// Real hidapi transport.
pub struct HidIo {
    device: HidDevice,
}

impl HidIo {
    pub fn open(api: &HidApi, path: &CStr) -> Result<Self, Fault> {
        let device = api.open_path(path).map_err(|e| fault("open", e))?;
        Ok(Self { device })
    }
}

impl Io for HidIo {
    fn write(&mut self, report: &[u8]) -> Result<(), Fault> {
        let written = self.device.write(report).map_err(|e| fault("write", e))?;
        // hidapi 2.6.7 windows-native returns 0 when WriteFile completes synchronously
        // and the transferred size (padded to the collection's output report length)
        // when it completes through the overlapped wait. Fewer bytes means the
        // collection's reports are shorter than the packet: the wrong endpoint.
        if written == 0 || written >= report.len() {
            Ok(())
        } else {
            Err(Fault::Io(format!(
                "short HID write ({written}/{} bytes)",
                report.len()
            )))
        }
    }

    fn feature(&mut self, report: &[u8]) -> Result<(), Fault> {
        self.device
            .send_feature_report(report)
            .map_err(|e| fault("send feature report", e))
    }

    fn get_feature(&mut self, buf: &mut [u8]) -> Result<usize, Fault> {
        self.device
            .get_feature_report(buf)
            .map_err(|e| fault("get feature report", e))
    }

    fn read_timeout(&mut self, buf: &mut [u8], timeout: Duration) -> Result<usize, Fault> {
        let ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
        self.device
            .read_timeout(buf, ms)
            .map_err(|e| fault("read", e))
    }

    fn report_descriptor(&mut self, buf: &mut [u8]) -> Result<usize, Fault> {
        self.device
            .get_report_descriptor(buf)
            .map_err(|e| fault("read report descriptor", e))
    }
}

/// Windows error codes that mean the device is no longer there.
const GONE_CODES: [i32; 6] = [
    2,    // ERROR_FILE_NOT_FOUND
    3,    // ERROR_PATH_NOT_FOUND
    31,   // ERROR_GEN_FAILURE (device stopped responding / removed)
    433,  // ERROR_NO_SUCH_DEVICE
    995,  // ERROR_OPERATION_ABORTED (I/O cancelled by removal)
    1167, // ERROR_DEVICE_NOT_CONNECTED
];

/// Maps a hidapi error to a typed fault. Never includes device paths: hidapi's
/// `OpenHidDeviceWithDeviceInfoError` carries a path and is reduced to a fixed text.
pub fn fault(operation: &str, error: HidError) -> Fault {
    match error {
        HidError::IoError { error } => match error.raw_os_error() {
            Some(code) => os_fault(operation, code),
            None => Fault::Io(format!("{operation} failed ({:?})", error.kind())),
        },
        // windows_native reports an expired overlapped wait as `WinError::WaitTimedOut`
        // wrapped in a HidApiError message (error.rs, `From<WinError> for HidError`).
        HidError::HidApiError { message } if message.contains("WaitTimedOut") => Fault::Timeout,
        // The other windows_native messages are `WinError: <variant>` and path-free.
        HidError::HidApiError { message } if message.starts_with("WinError:") => {
            Fault::Io(format!("{operation} failed ({message})"))
        }
        HidError::IncompleteSendError { sent, all } => {
            Fault::Io(format!("{operation} sent {sent} of {all} bytes"))
        }
        _ => Fault::Io(format!("{operation} failed")),
    }
}

/// Maps a raw Windows error code.
pub fn os_fault(operation: &str, code: i32) -> Fault {
    match code {
        // ERROR_SHARING_VIOLATION: another program opened the collection exclusively.
        32 => Fault::Busy,
        // ERROR_ACCESS_DENIED: hidapi falls back to a no-access handle when a read/write
        // open is refused (exclusive holder), so the first report I/O fails with this.
        5 => Fault::Busy,
        // ERROR_SEM_TIMEOUT
        121 => Fault::Timeout,
        code if GONE_CODES.contains(&code) => Fault::Gone,
        code => Fault::Io(format!("{operation} failed (Windows error {code})")),
    }
}

pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// What a [`MockIo`] saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sent {
    Write(Vec<u8>),
    Feature(Vec<u8>),
    /// A feature read, with the report id asked for.
    GetFeature(u8),
}

/// Recording transport with scripted replies.
#[derive(Default)]
pub struct MockIo {
    /// Every packet in order (only while `record` is set).
    pub sent: Vec<Sent>,
    /// Input reports already queued, returned by `read_timeout` in order. Empty
    /// means "nothing arrived".
    pub reads: VecDeque<Vec<u8>>,
    /// Scripted answers: each output report written releases the next batch into
    /// `reads`, so a drain before a query cannot swallow the query's reply.
    pub replies: VecDeque<Vec<Vec<u8>>>,
    /// Replies returned by `get_feature`, in order. Empty means a timeout.
    pub features: VecDeque<Vec<u8>>,
    /// Report descriptor returned by `report_descriptor`; `None` means unavailable.
    pub descriptor: Option<Vec<u8>>,
    record: bool,
    /// Device key for `DRY` log lines; `None` keeps the mock silent.
    echo: Option<String>,
}

impl MockIo {
    /// Forgets what was written so far.
    #[cfg(test)]
    pub fn clear(&mut self) {
        self.sent.clear();
    }

    /// Silent mock that records everything (tests).
    #[cfg(test)]
    pub fn new() -> Self {
        Self {
            record: true,
            ..Self::default()
        }
    }

    /// Dry-run transport: logs every packet to stderr, records nothing, so a long
    /// running `--dry-run` engine does not grow.
    pub fn dry_run(key: &str) -> Self {
        Self {
            echo: Some(key.to_owned()),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub fn with_reads(mut self, reads: impl IntoIterator<Item = Vec<u8>>) -> Self {
        self.reads.extend(reads);
        self
    }

    /// Queues one batch of input reports per future output report.
    #[cfg(test)]
    pub fn with_replies(mut self, batches: impl IntoIterator<Item = Vec<Vec<u8>>>) -> Self {
        self.replies.extend(batches);
        self
    }

    #[cfg(test)]
    pub fn with_features(mut self, features: impl IntoIterator<Item = Vec<u8>>) -> Self {
        self.features.extend(features);
        self
    }

    #[cfg(test)]
    pub fn with_descriptor(mut self, descriptor: &[u8]) -> Self {
        self.descriptor = Some(descriptor.to_vec());
        self
    }

    /// Output reports written so far.
    #[cfg(test)]
    pub fn writes(&self) -> Vec<&[u8]> {
        self.sent
            .iter()
            .filter_map(|s| match s {
                Sent::Write(bytes) => Some(bytes.as_slice()),
                _ => None,
            })
            .collect()
    }

    /// Feature reports sent so far.
    #[cfg(test)]
    pub fn feature_reports(&self) -> Vec<&[u8]> {
        self.sent
            .iter()
            .filter_map(|s| match s {
                Sent::Feature(bytes) => Some(bytes.as_slice()),
                _ => None,
            })
            .collect()
    }

    fn log(&mut self, sent: Sent) {
        if let Some(key) = &self.echo {
            match &sent {
                Sent::Write(bytes) | Sent::Feature(bytes) => {
                    eprintln!("DRY {key} {}", hex(bytes));
                }
                Sent::GetFeature(_) => {}
            }
        }
        if self.record {
            self.sent.push(sent);
        }
    }
}

impl Io for MockIo {
    fn write(&mut self, report: &[u8]) -> Result<(), Fault> {
        self.log(Sent::Write(report.to_vec()));
        if let Some(batch) = self.replies.pop_front() {
            self.reads.extend(batch);
        }
        Ok(())
    }

    fn feature(&mut self, report: &[u8]) -> Result<(), Fault> {
        self.log(Sent::Feature(report.to_vec()));
        Ok(())
    }

    fn get_feature(&mut self, buf: &mut [u8]) -> Result<usize, Fault> {
        self.log(Sent::GetFeature(buf.first().copied().unwrap_or(0)));
        let reply = self.features.pop_front().ok_or(Fault::Timeout)?;
        let n = reply.len().min(buf.len());
        buf[..n].copy_from_slice(&reply[..n]);
        Ok(n)
    }

    fn read_timeout(&mut self, buf: &mut [u8], _timeout: Duration) -> Result<usize, Fault> {
        let Some(reply) = self.reads.pop_front() else {
            return Ok(0);
        };
        let n = reply.len().min(buf.len());
        buf[..n].copy_from_slice(&reply[..n]);
        Ok(n)
    }

    fn report_descriptor(&mut self, buf: &mut [u8]) -> Result<usize, Fault> {
        let descriptor = self
            .descriptor
            .as_ref()
            .ok_or_else(|| Fault::Io("read report descriptor failed".into()))?;
        let n = descriptor.len().min(buf.len());
        buf[..n].copy_from_slice(&descriptor[..n]);
        Ok(n)
    }
}

/// Remembers what each independent block of a device (a channel, a zone) was last sent,
/// so a frame costs only the blocks that differ. Unchanged blocks are due again after
/// [`Blocks::REFRESH`], which repairs what another program or the firmware changed.
#[derive(Default)]
pub struct Blocks(Vec<Option<(Instant, Vec<Rgb>)>>);

impl Blocks {
    ///
    /// Half the worker's keep-alive: a block that is still young when its neighbours
    /// change waits for the keep-alive after that, 3 s at most.
    pub const REFRESH: Duration = Duration::from_secs(1);

    /// Whether block `index` has to be sent to show `colors`.
    pub fn due(&self, index: usize, colors: &[Rgb], now: Instant) -> bool {
        !matches!(self.0.get(index), Some(Some((at, last)))
            if last == colors && now.saturating_duration_since(*at) < Self::REFRESH)
    }

    /// Block `index` was sent at `now`.
    pub fn sent(&mut self, index: usize, colors: &[Rgb], now: Instant) {
        if self.0.len() <= index {
            self.0.resize(index + 1, None);
        }
        let (at, last) = self.0[index].get_or_insert_with(|| (now, Vec::new()));
        *at = now;
        last.clear();
        last.extend_from_slice(colors);
    }

    /// Block `index` may show anything: send it next time.
    pub fn forget_block(&mut self, index: usize) {
        if let Some(block) = self.0.get_mut(index) {
            *block = None;
        }
    }

    /// The device may show anything: send everything next time.
    pub fn forget(&mut self) {
        self.0.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_are_due_when_they_differ_or_age() {
        let (mut blocks, now) = (Blocks::default(), Instant::now());
        let (a, b) = ([[1, 2, 3]; 2], [[4, 5, 6]; 2]);
        assert!(blocks.due(1, &a, now), "never sent");
        blocks.sent(1, &a, now);
        assert!(blocks.due(0, &a, now), "another block");
        assert!(!blocks.due(1, &a, now));
        assert!(blocks.due(1, &b, now), "another colour");
        assert!(blocks.due(1, &a[..1], now), "another length");
        assert!(blocks.due(1, &a, now + Blocks::REFRESH));
        blocks.sent(1, &b, now);
        assert!(!blocks.due(1, &b, now));
        blocks.forget_block(1);
        blocks.forget_block(7);
        assert!(blocks.due(1, &b, now));
        blocks.sent(1, &b, now);
        blocks.forget();
        assert!(blocks.due(1, &b, now));
    }

    #[test]
    fn windows_errors_map_to_faults() {
        assert_eq!(os_fault("open", 32), Fault::Busy);
        assert_eq!(os_fault("write", 1167), Fault::Gone);
        assert_eq!(os_fault("write", 31), Fault::Gone);
        assert_eq!(os_fault("write", 995), Fault::Gone);
        assert_eq!(os_fault("write", 2), Fault::Gone);
        assert_eq!(
            os_fault("write", 87),
            Fault::Io("write failed (Windows error 87)".into())
        );
        let timed_out = HidError::HidApiError {
            message: "WinError: WaitTimedOut".into(),
        };
        assert_eq!(fault("write", timed_out), Fault::Timeout);
        let io = HidError::IoError {
            error: std::io::Error::from_raw_os_error(32),
        };
        assert_eq!(fault("open", io), Fault::Busy);
        let foreign = HidError::HidApiError {
            message: r"\\?\hid#vid_1234 something".into(),
        };
        assert_eq!(fault("open", foreign), Fault::Io("open failed".into()));
    }

    #[test]
    fn mock_records_and_replays() {
        let mut io = MockIo::new().with_replies([vec![vec![1, 2, 3]]]);
        let mut buf = [0; 8];
        assert_eq!(io.read_timeout(&mut buf, Duration::ZERO).unwrap(), 0);
        io.write(&[9, 8]).unwrap();
        io.feature(&[7]).unwrap();
        assert_eq!(io.read_timeout(&mut buf, Duration::ZERO).unwrap(), 3);
        assert_eq!(io.read_timeout(&mut buf, Duration::ZERO).unwrap(), 0);
        buf[0] = 5;
        assert_eq!(io.get_feature(&mut buf), Err(Fault::Timeout));
        assert_eq!(io.sent.last(), Some(&Sent::GetFeature(5)));
        assert!(io.report_descriptor(&mut buf).is_err());
        let mut io = io.with_descriptor(&[1, 2, 3]);
        assert_eq!(io.report_descriptor(&mut buf), Ok(3));
        assert_eq!(&buf[..3], &[1, 2, 3]);
        assert_eq!(io.writes(), vec![&[9u8, 8][..]]);
        assert_eq!(io.feature_reports(), vec![&[7u8][..]]);
        assert_eq!(hex(&[0xec, 0x0b]), "ec0b");
    }

    #[test]
    fn dry_run_mock_logs_but_keeps_nothing() {
        let mut io = MockIo::dry_run("test#0000");
        io.write(&[0xec, 0x40]).unwrap();
        io.feature(&[0x00, 0x1f]).unwrap();
        assert!(io.sent.is_empty());
    }
}
