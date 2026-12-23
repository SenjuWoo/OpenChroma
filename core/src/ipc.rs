//! Typed process roles, channels and events (see docs/DECISIONS.md ADR-007).
//!
//! | Object            | Writer          | Reader          | Payload                 |
//! |-------------------|-----------------|-----------------|-------------------------|
//! | `status`          | engine          | studio          | JSON [`Status`]         |
//! | `inventory`       | engine          | studio          | JSON [`Inventory`]      |
//! | `control`         | studio          | engine          | JSON [`Control`]        |
//! | `grid`            | capture helper  | engine          | binary [`GridFrame`]    |
//! | `input`           | agent           | engine, studio  | binary [`KeyRing`]      |
//! | `audio`           | audio helper    | engine, studio  | binary [`AudioFrame`]   |
//! | `override`        | agent           | engine          | JSON [`Override`]       |
//! | `command`         | agent           | studio          | JSON [`CommandMsg`]     |
//! | `needs`           | engine          | agent           | JSON [`NeedsMsg`]       |
//! | `agent`           | agent           | studio          | JSON [`AgentStatus`]    |
//! | events `wake`     | studio, agent   | engine          | control changed         |
//! | events `stop`, `rescan`, `recover` | studio | engine | commands                |
//! | events `input`, `override` | agent  | engine          | new keys / override     |
//! | event `command`   | agent           | studio          | a command is waiting    |
//! | event `needs`     | engine          | agent           | needs changed           |
//! | events `agent.quit`, `studio.quit` | anyone | agent, studio | quit          |
//! | instances `engine`, `studio`, `capture`, `agent`, `audio` | each process | anyone | liveness |

use crate::{
    Control, GRID_CELLS, Inventory, Rgb, Status,
    bus::{Channel, Event, Instance},
    effect::{Audio, BANDS, KeyEvent, MAX_KEYS},
};
use serde::{Serialize, de::DeserializeOwned};
use std::io;

pub const ROLE_ENGINE: &str = "engine";
pub const ROLE_STUDIO: &str = "studio";
pub const ROLE_CAPTURE: &str = "capture";
pub const ROLE_AGENT: &str = "agent";
pub const ROLE_AUDIO: &str = "audio";

pub const STATUS: (&str, usize) = ("status", 64 * 1024);
pub const INVENTORY: (&str, usize) = ("inventory", 256 * 1024);
pub const CONTROL: (&str, usize) = ("control", 256 * 1024);
pub const GRID: (&str, usize) = ("grid", GridFrame::BYTES);
pub const INPUT: (&str, usize) = ("input", KeyRing::BYTES);
pub const AUDIO: (&str, usize) = ("audio", AudioFrame::BYTES);
pub const OVERRIDE: (&str, usize) = ("override", 128 * 1024);
pub const COMMAND: (&str, usize) = ("command", 4 * 1024);
pub const NEEDS: (&str, usize) = ("needs", 256);
pub const AGENT: (&str, usize) = ("agent", 4 * 1024);

pub const EVENT_WAKE: &str = "wake";
pub const EVENT_STOP: &str = "stop";
pub const EVENT_RESCAN: &str = "rescan";
pub const EVENT_RECOVER: &str = "recover";
pub const EVENT_INPUT: &str = "input";
pub const EVENT_OVERRIDE: &str = "override";
/// Set by the capture helper when the grid or its state changed (not on heartbeats).
pub const EVENT_GRID: &str = "grid";
/// Set by the music helper when the levels changed.
pub const EVENT_AUDIO: &str = "audio";
pub const EVENT_COMMAND: &str = "command";
pub const EVENT_NEEDS: &str = "needs";
pub const EVENT_AGENT_QUIT: &str = "agent.quit";
pub const EVENT_STUDIO_QUIT: &str = "studio.quit";
/// The studio window closed while lighting keeps running: the agent shows its one-time
/// note.
pub const EVENT_AGENT_HINT: &str = "agent.hint";

pub fn channel((name, capacity): (&str, usize)) -> io::Result<Channel> {
    Channel::open(name, capacity)
}

pub fn send_json<T: Serialize>(
    channel: &mut Channel,
    value: &T,
    scratch: &mut Vec<u8>,
) -> io::Result<u64> {
    scratch.clear();
    serde_json::to_writer(&mut *scratch, value)?;
    channel.write(scratch)
}

/// Reads and decodes a JSON message if it changed since the last call on this handle.
pub fn recv_json<T: DeserializeOwned>(channel: &mut Channel, scratch: &mut Vec<u8>) -> Option<T> {
    channel.read_new(scratch)?;
    serde_json::from_slice(scratch).ok()
}

/// Reads and decodes the current JSON message regardless of whether it changed.
pub fn peek_json<T: DeserializeOwned>(channel: &Channel, scratch: &mut Vec<u8>) -> Option<T> {
    channel.read(scratch)?;
    serde_json::from_slice(scratch).ok()
}

/// Signals a named event (creating it if nobody listens yet).
pub fn signal(event: &str) -> io::Result<()> {
    Event::open(event).map(|e| e.set())
}

pub fn engine_running() -> bool {
    Instance::is_held(ROLE_ENGINE)
}

pub fn studio_open() -> bool {
    Instance::is_held(ROLE_STUDIO)
}

pub fn agent_running() -> bool {
    Instance::is_held(ROLE_AGENT)
}

/// Recent key presses from the agent, in keyboard-outline coordinates (0..1). Sensitive
/// (a position identifies a key): lives only in session memory, never logged or saved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyRing {
    /// Increases with every press.
    pub seq: u64,
    /// Oldest first, at most [`MAX_KEYS`].
    pub keys: Vec<KeyEvent>,
}

impl KeyRing {
    pub const BYTES: usize = 16 + MAX_KEYS * 16;

    /// Adds a press, dropping the oldest beyond [`MAX_KEYS`].
    pub fn push(&mut self, key: KeyEvent) {
        if self.keys.len() >= MAX_KEYS {
            self.keys.remove(0);
        }
        self.keys.push(key);
        self.seq += 1;
    }

    pub fn encode(&self, out: &mut Vec<u8>) {
        out.clear();
        out.extend_from_slice(&self.seq.to_le_bytes());
        let n = self.keys.len().min(MAX_KEYS);
        out.extend_from_slice(&(n as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for i in 0..MAX_KEYS {
            let k = self.keys[self.keys.len() - n..]
                .get(i)
                .copied()
                .unwrap_or_default();
            out.extend_from_slice(&k.at_ms.to_le_bytes());
            out.extend_from_slice(&k.x.to_le_bytes());
            out.extend_from_slice(&k.y.to_le_bytes());
        }
    }

    /// Decodes and sanitises: positions clamped to 0..1, non-finite values and presses
    /// older than [`crate::effect::KEY_WINDOW_MS`] or in the future dropped.
    pub fn decode(bytes: &[u8], now_ms: u64) -> Option<Self> {
        if bytes.len() != Self::BYTES {
            return None;
        }
        let u64_at = |i: usize| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let f32_at = |i: usize| f32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let n = (u32_at(8) as usize).min(MAX_KEYS);
        let keys = (0..n)
            .map(|i| {
                let at = 16 + i * 16;
                KeyEvent {
                    at_ms: u64_at(at),
                    x: f32_at(at + 8),
                    y: f32_at(at + 12),
                }
            })
            .filter(|k| {
                k.x.is_finite()
                    && k.y.is_finite()
                    && k.at_ms <= now_ms + 1000
                    && now_ms.saturating_sub(k.at_ms) < crate::effect::KEY_WINDOW_MS
            })
            .map(|k| KeyEvent {
                x: k.x.clamp(0.0, 1.0),
                y: k.y.clamp(0.0, 1.0),
                ..k
            })
            .collect();
        Some(Self {
            seq: u64_at(0),
            keys,
        })
    }
}

/// Audio helper state reported in every frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum AudioState {
    #[default]
    Starting = 0,
    Running = 1,
    Recovering = 2,
    /// No output device or loopback refused; retrying slowly.
    Unavailable = 3,
}

impl AudioState {
    fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Running,
            2 => Self::Recovering,
            3 => Self::Unavailable,
            _ => Self::Starting,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Starting => "Starting",
            Self::Running => "Running",
            Self::Recovering => "Recovering",
            Self::Unavailable => "Unavailable",
        }
    }
}

/// Fixed 64-byte frame from the audio helper: heartbeat plus smoothed levels as bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AudioFrame {
    /// Helper's clock (wall ms); advances with every frame.
    pub tick_ms: u64,
    pub state: AudioState,
    pub restarts: u32,
    /// Wall-clock ms of the last beat; 0 = none yet.
    pub beat_ms: u64,
    pub audio: Audio,
}

impl AudioFrame {
    pub const BYTES: usize = 64;

    pub fn encode(&self, out: &mut Vec<u8>) {
        let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
        out.clear();
        out.extend_from_slice(&self.tick_ms.to_le_bytes());
        out.extend_from_slice(&(self.state as u32).to_le_bytes());
        out.extend_from_slice(&self.restarts.to_le_bytes());
        out.extend_from_slice(&self.beat_ms.to_le_bytes());
        let a = &self.audio;
        out.extend_from_slice(&[byte(a.level), byte(a.bass), byte(a.mid), byte(a.treble)]);
        out.extend(a.bands.iter().map(|&v| byte(v)));
        out.resize(Self::BYTES, 0);
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::BYTES {
            return None;
        }
        let u64_at = |i: usize| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let unit = |b: u8| f32::from(b) / 255.0;
        let beat_ms = u64_at(16);
        Some(Self {
            tick_ms: u64_at(0),
            state: AudioState::from_u32(u32_at(8)),
            restarts: u32_at(12),
            beat_ms,
            audio: Audio {
                level: unit(bytes[24]),
                bass: unit(bytes[25]),
                mid: unit(bytes[26]),
                treble: unit(bytes[27]),
                bands: std::array::from_fn(|i| unit(bytes[28 + i])),
                beat_ms,
            },
        })
    }
}

const _: () = assert!(28 + BANDS <= AudioFrame::BYTES);

/// Capture helper state reported in every grid frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum CaptureState {
    #[default]
    Starting = 0,
    Running = 1,
    Recovering = 2,
    /// Duplication refused (session limit, secure desktop); retrying slowly.
    Unavailable = 3,
}

impl CaptureState {
    fn from_u32(v: u32) -> Self {
        match v {
            1 => Self::Running,
            2 => Self::Recovering,
            3 => Self::Unavailable,
            _ => Self::Starting,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Starting => "Starting",
            Self::Running => "Running",
            Self::Recovering => "Recovering",
            Self::Unavailable => "Unavailable",
        }
    }
}

/// Fixed binary frame from the capture helper: a heartbeat plus the latest grid.
#[derive(Clone, Debug, PartialEq)]
pub struct GridFrame {
    /// Helper's monotonic tick (ms); advances on every heartbeat even without new pixels.
    pub tick_ms: u64,
    /// Increases each time new pixels arrive.
    pub frame: u64,
    pub state: CaptureState,
    pub resets: u32,
    pub display: u32,
    pub cells: Vec<Rgb>,
}

impl Default for GridFrame {
    fn default() -> Self {
        Self {
            tick_ms: 0,
            frame: 0,
            state: CaptureState::Starting,
            resets: 0,
            display: 0,
            cells: vec![[0; 3]; GRID_CELLS],
        }
    }
}

impl GridFrame {
    pub const BYTES: usize = 32 + GRID_CELLS * 3;

    pub fn encode(&self, out: &mut Vec<u8>) {
        out.clear();
        out.extend_from_slice(&self.tick_ms.to_le_bytes());
        out.extend_from_slice(&self.frame.to_le_bytes());
        out.extend_from_slice(&(self.state as u32).to_le_bytes());
        out.extend_from_slice(&self.resets.to_le_bytes());
        out.extend_from_slice(&self.display.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for i in 0..GRID_CELLS {
            out.extend_from_slice(&self.cells.get(i).copied().unwrap_or_default());
        }
    }

    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() != Self::BYTES {
            return None;
        }
        let u64_at = |i: usize| u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let u32_at = |i: usize| u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        Some(Self {
            tick_ms: u64_at(0),
            frame: u64_at(8),
            state: CaptureState::from_u32(u32_at(16)),
            resets: u32_at(20),
            display: u32_at(24),
            cells: bytes[32..].as_chunks::<3>().0.to_vec(),
        })
    }
}

/// Convenience bundle used by the studio.
pub struct StudioLink {
    pub status: Channel,
    pub inventory: Channel,
    pub control: Channel,
    wake: Event,
    scratch: Vec<u8>,
}

impl StudioLink {
    pub fn open() -> io::Result<Self> {
        Ok(Self {
            status: channel(STATUS)?,
            inventory: channel(INVENTORY)?,
            control: channel(CONTROL)?,
            wake: Event::open(EVENT_WAKE)?,
            scratch: Vec::with_capacity(16 * 1024),
        })
    }

    /// Latest engine status if the engine published one in the last 4 seconds.
    pub fn status(&mut self) -> Option<Status> {
        let status: Status = peek_json(&self.status, &mut self.scratch)?;
        (crate::now_ms().abs_diff(status.timestamp_ms) < 4000).then_some(status)
    }

    pub fn inventory(&mut self) -> Option<Inventory> {
        recv_json(&mut self.inventory, &mut self.scratch)
    }

    pub fn send(&mut self, control: &Control) -> io::Result<()> {
        send_json(&mut self.control, control, &mut self.scratch)?;
        self.wake.set();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_frame_round_trip() {
        let mut frame = GridFrame {
            tick_ms: 7,
            frame: 9,
            state: CaptureState::Recovering,
            resets: 3,
            display: 1,
            ..Default::default()
        };
        frame.cells[5] = [1, 2, 3];
        let mut bytes = Vec::new();
        frame.encode(&mut bytes);
        assert_eq!(bytes.len(), GridFrame::BYTES);
        assert_eq!(GridFrame::decode(&bytes), Some(frame));
        assert_eq!(GridFrame::decode(&bytes[1..]), None);
    }

    #[test]
    fn key_ring_round_trip() {
        let mut ring = KeyRing::default();
        for i in 0..20u64 {
            ring.push(KeyEvent {
                at_ms: 10_000 + i,
                x: 0.1,
                y: 0.9,
            });
        }
        assert_eq!(ring.keys.len(), MAX_KEYS);
        assert_eq!(ring.keys[0].at_ms, 10_004, "oldest dropped");
        let mut bytes = Vec::new();
        ring.encode(&mut bytes);
        assert_eq!(bytes.len(), KeyRing::BYTES);
        assert_eq!(KeyRing::decode(&bytes, 10_100), Some(ring));
        assert_eq!(KeyRing::decode(&bytes[1..], 10_100), None);
    }

    #[test]
    fn hostile_key_ring_is_clamped() {
        let ring = KeyRing {
            seq: 1,
            keys: vec![
                KeyEvent {
                    at_ms: 50_000,
                    x: 7.0,
                    y: -3.0,
                },
                KeyEvent {
                    at_ms: 50_000,
                    x: f32::NAN,
                    y: 0.5,
                },
                KeyEvent {
                    at_ms: 1,
                    x: 0.5,
                    y: 0.5,
                },
                KeyEvent {
                    at_ms: u64::MAX,
                    x: 0.5,
                    y: 0.5,
                },
            ],
        };
        let mut bytes = Vec::new();
        ring.encode(&mut bytes);
        // A count field larger than the ring is capped, never read past the buffer.
        bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        let got = KeyRing::decode(&bytes, 50_100).unwrap();
        assert_eq!(got.keys.len(), 1, "NaN, stale and future presses dropped");
        assert_eq!((got.keys[0].x, got.keys[0].y), (1.0, 0.0));
    }

    #[test]
    fn audio_frame_round_trip() {
        let frame = AudioFrame {
            tick_ms: 99,
            state: AudioState::Running,
            restarts: 2,
            beat_ms: 1234,
            audio: Audio {
                level: 1.0,
                bass: 0.0,
                mid: 128.0 / 255.0,
                treble: 1.0,
                bands: std::array::from_fn(|i| i as f32 / 15.0 * (255.0 / 255.0)),
                beat_ms: 1234,
            },
        };
        let mut bytes = Vec::new();
        frame.encode(&mut bytes);
        assert_eq!(bytes.len(), AudioFrame::BYTES);
        let back = AudioFrame::decode(&bytes).unwrap();
        assert_eq!(
            (back.tick_ms, back.state, back.restarts),
            (99, AudioState::Running, 2)
        );
        assert_eq!(back.audio.beat_ms, 1234);
        assert!((back.audio.mid - frame.audio.mid).abs() < 1e-6);
        for i in 0..BANDS {
            assert!((back.audio.bands[i] - frame.audio.bands[i]).abs() <= 0.5 / 255.0);
        }
        assert_eq!(AudioFrame::decode(&bytes[..63]), None);
    }

    #[test]
    fn json_messages_fit_their_channels() {
        let look = crate::Scene {
            custom: crate::effect::builtin(crate::Effect::Music),
            ..crate::Scene::default()
        };
        let o = crate::Override {
            revision: 1,
            reason: "x".repeat(64),
            enabled: Some(false),
            dim: Some(0.5),
            look: Some(look),
        };
        assert!(serde_json::to_vec(&o).unwrap().len() < OVERRIDE.1);
        let c = crate::CommandMsg {
            seq: 1,
            command: crate::Command::Profile("p".repeat(64)),
        };
        assert!(serde_json::to_vec(&c).unwrap().len() < COMMAND.1);
        assert!(
            serde_json::to_vec(&crate::NeedsMsg::default())
                .unwrap()
                .len()
                < NEEDS.1
        );
    }

    #[test]
    fn status_fits_its_channel_with_a_full_grid() {
        let status = Status {
            grid: vec![[255; 3]; GRID_CELLS],
            devices: (0..16)
                .map(|i| crate::DeviceStatus {
                    key: format!("device-{i}"),
                    error: "x".repeat(120),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert!(serde_json::to_vec(&status).unwrap().len() < STATUS.1);
    }
}
