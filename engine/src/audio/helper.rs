//! Body of `openchroma-engine --audio`: drains loopback packets on a 10 ms timer, analyses
//! them and publishes an [`AudioFrame`] about 60 times a second, also as a heartbeat while
//! no device is available. Samples stay in this process and are never stored or logged.

use super::analysis::{Analyzer, WINDOW};
use super::loopback::{self, Endpoints, Loopback};
use chroma_core::{
    Audio,
    bus::{Channel, Event},
    ipc::{self, AudioFrame, AudioState},
    now_ms,
};
use std::time::{Duration, Instant};

/// Packet read period.
const READ_PERIOD: Duration = Duration::from_millis(10);
/// Frame publish period (about 60 Hz).
const PUBLISH_PERIOD: Duration = Duration::from_micros(16_667);
/// How often the default render endpoint is compared with the open one.
const DEVICE_POLL: Duration = Duration::from_secs(1);
/// Retry period while there is no render device or loopback is refused.
const RETRY_UNAVAILABLE: Duration = Duration::from_secs(5);
/// Reopen delay after the endpoint was invalidated (unplugged, format change).
const REOPEN_INVALIDATED: Duration = Duration::from_millis(200);
/// Reopen delay after any other stream error.
const REOPEN_ERROR: Duration = Duration::from_secs(1);
/// Engine liveness check period.
const ENGINE_POLL: Duration = Duration::from_millis(500);
/// The helper exits when the engine role has not been held for this long.
const ENGINE_GONE: Duration = Duration::from_secs(3);
/// Loopback sends no packets while nothing plays; after this gap time is fed as silence.
const PACKET_GAP: Duration = Duration::from_millis(50);

/// Runs until the engine is gone. Returns the process exit code.
pub fn run(channel: Channel) -> i32 {
    let start = Instant::now();
    let mut helper = Helper::new(channel, start);
    let mut engine_seen = start;
    let mut next_engine = start;
    let mut next_read = start;
    let mut next_device = start + DEVICE_POLL;
    let mut next_publish = start;
    loop {
        let now = Instant::now();
        if now >= next_engine {
            if ipc::engine_running() {
                engine_seen = now;
            } else if now.duration_since(engine_seen) >= ENGINE_GONE {
                return 0;
            }
            next_engine = now + ENGINE_POLL;
        }
        if now >= next_read {
            helper.read(now);
            next_read = advance(next_read, READ_PERIOD, now);
        }
        if now >= next_device {
            helper.check_device(now);
            next_device = now + DEVICE_POLL;
        }
        if now >= next_publish {
            helper.publish();
            next_publish = advance(next_publish, PUBLISH_PERIOD, now);
        }
        let wake = next_read.min(next_publish);
        std::thread::sleep(wake.saturating_duration_since(Instant::now()));
    }
}

/// Next due time on a fixed schedule; ticks missed during a stall are skipped.
fn advance(due: Instant, period: Duration, now: Instant) -> Instant {
    let next = due + period;
    if next <= now { now + period } else { next }
}

/// Loopback source, analysis and the outgoing channel.
struct Helper {
    channel: Channel,
    changed: Option<Event>,
    /// Levels the engine was last woken for.
    signalled: Option<Audio>,
    bytes: Vec<u8>,
    com: bool,
    endpoints: Option<Endpoints>,
    source: Option<Loopback>,
    analyzer: Analyzer,
    state: AudioState,
    restarts: u32,
    open_at: Instant,
    /// Time up to which the analyser has samples (real or silence).
    fed_until: Instant,
}

impl Helper {
    fn new(channel: Channel, now: Instant) -> Self {
        Self {
            channel,
            changed: Event::open(ipc::EVENT_AUDIO).ok(),
            signalled: None,
            bytes: Vec::with_capacity(AudioFrame::BYTES),
            com: false,
            endpoints: None,
            source: None,
            analyzer: Analyzer::new(48_000),
            state: AudioState::Starting,
            restarts: 0,
            open_at: now,
            fed_until: now,
        }
    }

    /// Drains waiting packets, or opens the stream when it is due.
    fn read(&mut self, now: Instant) {
        let Some(source) = self.source.as_mut() else {
            if now >= self.open_at {
                self.open(now);
            }
            return;
        };
        let analyzer = &mut self.analyzer;
        match source.drain(&mut |sample| analyzer.push(sample)) {
            Ok(0) => {
                let gap = now.saturating_duration_since(self.fed_until);
                if gap >= PACKET_GAP {
                    let samples = gap.as_secs_f32() * source.rate() as f32;
                    analyzer.push_silence((samples as usize).min(WINDOW));
                    self.fed_until = now;
                }
            }
            Ok(_) => self.fed_until = now,
            Err(error) => {
                let delay = if loopback::invalidated(&error) {
                    REOPEN_INVALIDATED
                } else {
                    REOPEN_ERROR
                };
                self.lose(now, delay);
            }
        }
    }

    /// Opens loopback on the default render endpoint.
    fn open(&mut self, now: Instant) {
        if !self.com {
            self.com = loopback::init_com();
        }
        if self.endpoints.is_none() && self.com {
            self.endpoints = Endpoints::new().ok();
        }
        let opened = self.endpoints.as_ref().map(Endpoints::open);
        match opened {
            Some(Ok(source)) => {
                self.analyzer.set_rate(source.rate());
                self.fed_until = now;
                self.source = Some(source);
                self.state = AudioState::Running;
            }
            Some(Err(_)) | None => self.unavailable(now),
        }
    }

    /// Reopens when the default render endpoint is no longer the open one.
    fn check_device(&mut self, now: Instant) {
        let Some(source) = &self.source else {
            return;
        };
        let current = self.endpoints.as_ref().and_then(Endpoints::default_id);
        if current.as_deref() == Some(source.id()) {
            return;
        }
        if current.is_some() {
            self.lose(now, Duration::ZERO);
        } else {
            self.source = None;
            self.restarts += 1;
            self.unavailable(now);
        }
    }

    /// Closes the stream and reopens it after `delay`.
    fn lose(&mut self, now: Instant, delay: Duration) {
        self.source = None;
        self.restarts += 1;
        self.state = AudioState::Recovering;
        self.open_at = now + delay;
    }

    fn unavailable(&mut self, now: Instant) {
        self.state = AudioState::Unavailable;
        self.open_at = now + RETRY_UNAVAILABLE;
    }

    /// Analyses the newest window and writes one frame (zero levels unless running).
    fn publish(&mut self) {
        let now = now_ms();
        let audio = if self.state == AudioState::Running {
            self.analyzer.frame(now)
        } else {
            Audio::default()
        };
        let frame = AudioFrame {
            tick_ms: now,
            state: self.state,
            restarts: self.restarts,
            beat_ms: audio.beat_ms,
            audio,
        };
        frame.encode(&mut self.bytes);
        // A busy channel (reader mid-copy) only delays this frame to the next one.
        if self.channel.write(&self.bytes).is_err() {
            return;
        }
        // Silence repeats the same frame: the engine reads that on its own slow poll.
        if self.signalled != Some(audio) {
            self.signalled = Some(audio);
            if let Some(event) = &self.changed {
                event.set();
            }
        }
    }
}
