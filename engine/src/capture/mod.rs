//! Screen sampling (docs/DECISIONS.md ADR-003).
//!
//! Capture runs in a helper process, `openchroma-engine.exe --capture <display>`, so a
//! driver call that never returns can be ended by killing a process instead of needing a
//! reboot. The pieces:
//!
//! * [`dxgi`]: DXGI Desktop Duplication with GPU mip downscale and a tiny staging read,
//!   behind the [`helper::FrameSource`] seam.
//! * [`helper`]: the helper's loop and its recovery state machine (backoff 100 ms to 2 s,
//!   forever). Publishes a [`GridFrame`] on every new frame and a heartbeat at least every
//!   250 ms.
//! * [`supervisor`]: engine side, no D3D. Spawns the helper in a kill-on-close job,
//!   reads the grid channel, kills and respawns the helper when its heartbeat is older
//!   than 3 s or it exits (backoff 1 s to 30 s).
//!
//! Wire format: the core [`GridFrame`] layout. Bytes 28..32, which `GridFrame::encode`
//! leaves zero and `GridFrame::decode` ignores, carry the helper's last fault code
//! ([`helper::Fault::code`]) so the engine can show a precise error such as the
//! duplication session limit.

mod dxgi;
mod helper;
#[cfg(test)]
mod live;
pub(crate) mod supervisor;

use chroma_core::{
    GRID_CELLS, Rgb,
    bus::{Event, Instance},
    ipc::{self, CaptureState, GridFrame, ROLE_CAPTURE},
};
use helper::Fault;
use std::{
    io,
    time::{Duration, Instant},
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

#[allow(unused_imports)] // Consumed by the engine runtime, which another package writes.
pub use supervisor::Supervisor;

/// Attached outputs in capture index order (primary first), e.g. `DISPLAY1 · 2560 × 1440`.
/// Uses a DXGI factory only; never creates a D3D device.
#[allow(dead_code)] // Consumed by the engine runtime (status `displays`), written later.
pub fn displays() -> Vec<String> {
    dxgi::displays()
}

/// Body of `openchroma-engine.exe --capture <display>`. Returns the process exit code.
pub fn run_helper(display: usize) -> i32 {
    // Per-monitor v2 before any DXGI call (ADR-003 item 5). Failure only means the
    // process already has an awareness context; DuplicateOutput is the fallback anyway.
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let _instance = match Instance::acquire(ROLE_CAPTURE) {
        Ok(instance) => instance,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return 0,
        Err(_) => return 2,
    };
    if !ipc::engine_running() {
        return 0;
    }
    let Ok(channel) = ipc::channel(ipc::GRID) else {
        return 3;
    };
    let host = ProcessHost {
        channel,
        changed: Event::open(ipc::EVENT_GRID).ok(),
        signalled: None,
        bytes: Vec::with_capacity(GridFrame::BYTES),
    };
    helper::Worker::new(dxgi::Dxgi::default(), host, display).run()
}

/// The helper's real environment: wall clock, thread sleep, engine liveness and the
/// shared-memory grid channel.
struct ProcessHost {
    channel: chroma_core::bus::Channel,
    changed: Option<Event>,
    /// Frame count and state the engine was last woken for.
    signalled: Option<(u64, CaptureState)>,
    bytes: Vec<u8>,
}

impl helper::Host for ProcessHost {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&mut self, duration: Duration) {
        std::thread::sleep(duration);
    }

    fn engine_alive(&mut self) -> bool {
        ipc::engine_running()
    }

    fn publish(&mut self, frame: &GridFrame, fault: Option<Fault>) {
        encode(frame, fault, &mut self.bytes);
        // A busy channel (engine mid-read) only delays this heartbeat to the next one.
        if self.channel.write(&self.bytes).is_err() {
            return;
        }
        // Wake the engine for news only; heartbeats are read on its own slow poll.
        let news = Some((frame.frame, frame.state));
        if self.signalled != news {
            self.signalled = news;
            if let Some(event) = &self.changed {
                event.set();
            }
        }
    }
}

const FAULT_OFFSET: usize = 28;
const CELLS_OFFSET: usize = 32;

/// Encodes `frame` in the core layout plus the fault code in the spare header word.
fn encode(frame: &GridFrame, fault: Option<Fault>, out: &mut Vec<u8>) {
    frame.encode(out);
    let code = fault.map_or(0, Fault::code);
    out[FAULT_OFFSET..FAULT_OFFSET + 4].copy_from_slice(&code.to_le_bytes());
}

/// Grid frame header decoded without allocating (the engine polls at ~60 Hz).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    tick_ms: u64,
    frame: u64,
    state: CaptureState,
    resets: u32,
    display: u32,
    fault: Option<Fault>,
}

/// Splits an encoded frame into its header and the raw `GRID_CELLS * 3` cell bytes.
fn parse(bytes: &[u8]) -> Option<(Header, &[u8])> {
    if bytes.len() != GridFrame::BYTES {
        return None;
    }
    let u64_at = |i: usize| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
    let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
    let state = match u32_at(16) {
        1 => CaptureState::Running,
        2 => CaptureState::Recovering,
        3 => CaptureState::Unavailable,
        _ => CaptureState::Starting,
    };
    let header = Header {
        tick_ms: u64_at(0),
        frame: u64_at(8),
        state,
        resets: u32_at(20),
        display: u32_at(24),
        fault: Fault::from_code(u32_at(FAULT_OFFSET)),
    };
    Some((header, &bytes[CELLS_OFFSET..]))
}

/// Copies raw cell bytes into `cells` without allocating.
fn copy_cells(bytes: &[u8], cells: &mut [Rgb]) {
    for (cell, chunk) in cells.iter_mut().zip(bytes.as_chunks::<3>().0) {
        *cell = *chunk;
    }
}

const _: () = assert!(GridFrame::BYTES == CELLS_OFFSET + GRID_CELLS * 3);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_matches_core_layout_and_carries_the_fault_code() {
        for (state, fault) in [
            (CaptureState::Starting, None),
            (CaptureState::Running, None),
            (CaptureState::Recovering, Some(Fault::AccessLost)),
            (CaptureState::Unavailable, Some(Fault::NotAvailable)),
        ] {
            let mut frame = GridFrame {
                tick_ms: 1234,
                frame: 99,
                state,
                resets: 7,
                display: 2,
                ..Default::default()
            };
            frame.cells[0] = [1, 2, 3];
            frame.cells[GRID_CELLS - 1] = [4, 5, 6];
            let mut bytes = Vec::new();
            encode(&frame, fault, &mut bytes);
            // The core decoder still accepts the frame and ignores the fault word.
            assert_eq!(GridFrame::decode(&bytes), Some(frame.clone()));
            let (header, raw) = parse(&bytes).unwrap();
            assert_eq!(
                header,
                Header {
                    tick_ms: 1234,
                    frame: 99,
                    state,
                    resets: 7,
                    display: 2,
                    fault,
                }
            );
            let mut cells = vec![[0; 3]; GRID_CELLS];
            copy_cells(raw, &mut cells);
            assert_eq!(cells, frame.cells);
        }
        assert!(parse(&[0; 10]).is_none());
    }

    #[test]
    fn every_fault_code_round_trips() {
        for fault in Fault::ALL {
            assert_eq!(Fault::from_code(fault.code()), Some(fault));
        }
        assert_eq!(Fault::from_code(0), None);
        assert_eq!(Fault::from_code(999), None);
    }
}
