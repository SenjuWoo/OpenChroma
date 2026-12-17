//! Music input (ADR-020): a helper process (`--audio`) captures the system mix through
//! WASAPI loopback and publishes smoothed levels; the engine side supervises it.
//!
//! * [`analysis`]: pure FFT, bands, gain, smoothing and beat detection (unit-tested with
//!   synthetic signals).
//! * [`loopback`]: WASAPI loopback of the default render endpoint. Never a microphone.
//! * [`helper`]: the helper's loop: 10 ms packet reads, about 60 frames a second, device
//!   change and loss recovery, exit 3 s after the engine is gone.
//! * [`Supervisor`]: engine side, the capture supervisor's [`Watch`] over the [`Music`]
//!   wire, so spawn, kill-on-close job, backoff, stale heartbeat (3 s), fresh window
//!   (1 s), linger (5 s) and helper RAM behave exactly as for screen capture.
//!
//! Contract for the engine: [`Supervisor::want`] each control pass, [`Supervisor::poll`]
//! for fresh levels (None while off or stale), [`Supervisor::status`] for `Status.audio`.
//!
//! Privacy: samples never leave the helper; they are not stored, logged or published.
//! Only the 64-byte [`AudioFrame`] of smoothed levels crosses the process boundary.

mod analysis;
mod helper;
mod loopback;

use crate::capture::supervisor::{ChannelFeed, ProcessLauncher, Watch, Wire, current_program};
use chroma_core::{
    Audio, AudioStatus,
    bus::Instance,
    ipc::{self, AudioFrame, AudioState, ROLE_AUDIO},
};
use std::{io, time::Instant};

/// The music helper's channel: one [`AudioFrame`] per publish.
#[derive(Default)]
pub struct Music {
    audio: Audio,
}

impl Wire for Music {
    const NAME: &'static str = "audio";
    type Header = AudioFrame;
    type Output = Audio;

    fn read(&mut self, bytes: &[u8], _target: usize) -> Option<AudioFrame> {
        let frame = AudioFrame::decode(bytes)?;
        if frame.state == AudioState::Running {
            self.audio = frame.audio;
        }
        Some(frame)
    }

    fn running(frame: &AudioFrame) -> bool {
        frame.state == AudioState::Running
    }

    fn frame(_: &AudioFrame) -> u64 {
        0
    }

    fn resets(frame: &AudioFrame) -> u64 {
        u64::from(frame.restarts)
    }

    fn label(frame: &AudioFrame) -> &'static str {
        frame.state.label()
    }

    fn fault(frame: &AudioFrame) -> Option<&'static str> {
        match frame.state {
            AudioState::Unavailable => Some(
                "No audio output device is available, or it refused loopback; retrying every 5 s",
            ),
            AudioState::Recovering => Some("The audio output device changed; reopening it"),
            AudioState::Starting | AudioState::Running => None,
        }
    }

    fn output(&self) -> &Audio {
        &self.audio
    }
}

/// Keeps the music helper alive while an active effect needs audio (ADR-020).
pub struct Supervisor {
    watch: Watch<ProcessLauncher, ChannelFeed, Music>,
    /// Level of the last fresh frame, 0 when stale.
    level: f32,
}

impl Supervisor {
    pub fn new() -> Self {
        Self {
            watch: Watch::with_wire(
                ProcessLauncher::new(current_program(), "audio", "--audio", false),
                ChannelFeed::new(ipc::AUDIO),
                Music::default(),
                Instant::now(),
            ),
            level: 0.0,
        }
    }

    /// Whether an active effect needs music input. `false` stops the helper 5 s later.
    pub fn want(&mut self, wanted: bool) {
        self.watch.want(wanted.then_some(0), Instant::now());
    }

    /// Latest fresh levels; `None` when the helper is off or stale (render as silence).
    pub fn poll(&mut self) -> Option<Audio> {
        let audio = self.watch.poll(Instant::now()).copied();
        self.level = audio.map_or(0.0, |audio| audio.level);
        audio
    }

    pub fn status(&self) -> AudioStatus {
        status(&self.watch, self.level)
    }

    /// Kills the helper and starts a fresh one once it has exited.
    pub fn restart(&mut self) {
        self.watch.restart(Instant::now());
    }

    /// Kills the helper now (engine exit).
    pub fn shutdown(&mut self) {
        self.watch.shutdown();
    }
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.watch.shutdown();
    }
}

/// `Status.audio` from a watch and the last delivered level.
fn status<L, F>(watch: &Watch<L, F, Music>, level: f32) -> AudioStatus
where
    L: crate::capture::supervisor::Launcher,
    F: crate::capture::supervisor::Feed,
{
    let state = watch.state();
    AudioStatus {
        state: state.to_string(),
        level: if state == "Running" { level } else { 0.0 },
        restarts: watch.resets(),
        helper_ram_mb: watch.helper_ram_mb(),
        error: watch.error().to_string(),
    }
}

/// Entry point of `openchroma-engine --audio`. Returns the process exit code.
pub fn run_helper() -> i32 {
    let _instance = match Instance::acquire(ROLE_AUDIO) {
        Ok(instance) => instance,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return 0,
        Err(_) => return 2,
    };
    let Ok(channel) = ipc::channel(ipc::AUDIO) else {
        return 3;
    };
    helper::run(channel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::supervisor::fake::{FakeFeed, FakeLauncher, Procs};
    use std::{cell::RefCell, collections::VecDeque, rc::Rc, time::Duration};

    struct Rig {
        t0: Instant,
        procs: Rc<RefCell<Procs>>,
        queue: Rc<RefCell<VecDeque<Vec<u8>>>>,
        watch: Watch<FakeLauncher, FakeFeed, Music>,
    }

    fn rig() -> Rig {
        let t0 = Instant::now();
        let procs = Rc::new(RefCell::new(Procs::default()));
        let feed = FakeFeed::default();
        let queue = feed.queue.clone();
        let watch = Watch::with_wire(FakeLauncher(procs.clone()), feed, Music::default(), t0);
        Rig {
            t0,
            procs,
            queue,
            watch,
        }
    }

    impl Rig {
        fn at(&self, ms: u64) -> Instant {
            self.t0 + Duration::from_millis(ms)
        }
        fn send(&self, state: AudioState, level: f32) {
            let frame = AudioFrame {
                tick_ms: 1,
                state,
                restarts: 0,
                beat_ms: 0,
                audio: Audio {
                    level,
                    ..Default::default()
                },
            };
            let mut bytes = Vec::new();
            frame.encode(&mut bytes);
            self.queue.borrow_mut().push_back(bytes);
        }
        /// Polls at `ms`, returning the delivered level.
        fn poll(&mut self, ms: u64) -> Option<f32> {
            let now = self.at(ms);
            self.watch.poll(now).map(|audio| audio.level)
        }
        fn want(&mut self, wanted: bool, ms: u64) {
            let now = self.at(ms);
            self.watch.want(wanted.then_some(0), now);
        }
        fn spawned(&self) -> usize {
            self.procs.borrow().spawned.len()
        }
        fn killed(&self, id: usize) -> bool {
            self.procs.borrow().killed[id]
        }
        fn status(&self, level: f32) -> AudioStatus {
            status(&self.watch, level)
        }
        /// A helper publishing every 250 ms from `from` to `to`.
        fn beat(&mut self, from: u64, to: u64, state: AudioState) {
            let mut ms = from;
            while ms <= to {
                self.send(state, 0.5);
                self.poll(ms);
                ms += 250;
            }
        }
    }

    #[test]
    fn audio_want_spawns_and_running_levels_are_delivered() {
        let mut rig = rig();
        assert_eq!(rig.status(0.0).state, "Off");
        rig.want(true, 0);
        assert_eq!(rig.procs.borrow().spawned, [0]);
        assert_eq!(rig.status(0.0).state, "Starting");
        assert_eq!(rig.poll(10), None, "no frame yet");
        rig.send(AudioState::Running, 0.5);
        let level = rig.poll(20).expect("fresh levels");
        assert!((level - 0.5).abs() < 1.0 / 255.0);
        let status = rig.status(level);
        assert_eq!(
            (status.state.as_str(), status.error.as_str()),
            ("Running", "")
        );
        assert!((status.level - 0.5).abs() < 1.0 / 255.0);
        rig.want(true, 30);
        assert_eq!(rig.spawned(), 1, "wanting again changes nothing");
    }

    #[test]
    fn audio_unwanted_helper_lingers_five_seconds_and_can_be_reclaimed() {
        let mut rig = rig();
        rig.want(true, 0);
        rig.beat(0, 1000, AudioState::Running);
        rig.want(false, 1000);
        rig.beat(1250, 3000, AudioState::Running);
        rig.want(true, 3000);
        rig.beat(3250, 9000, AudioState::Running);
        assert_eq!(rig.spawned(), 1, "reclaimed within the linger");
        assert!(!rig.killed(0));
        rig.want(false, 9000);
        rig.beat(9250, 13_999, AudioState::Running);
        assert!(!rig.killed(0));
        rig.poll(14_000);
        assert!(rig.killed(0));
        let status = rig.status(0.5);
        assert_eq!(status.state, "Off");
        assert_eq!((status.level, status.helper_ram_mb), (0.0, 0.0));
        rig.poll(60_000);
        assert_eq!(rig.spawned(), 1, "not respawned while unwanted");
    }

    #[test]
    fn audio_silent_helper_is_killed_after_three_seconds_and_respawned() {
        let mut rig = rig();
        rig.want(true, 0);
        rig.send(AudioState::Running, 0.5);
        assert!(rig.poll(0).is_some());
        rig.poll(3000);
        assert!(!rig.killed(0));
        rig.poll(3001);
        assert!(rig.killed(0));
        let status = rig.status(0.0);
        assert_eq!(status.state, "Recovering");
        assert!(status.error.contains("audio helper stopped responding"));
        assert_eq!(status.restarts, 1);
        rig.poll(4000);
        assert_eq!(rig.spawned(), 1, "1 s backoff");
        rig.poll(4001);
        assert_eq!(rig.spawned(), 2);
        rig.send(AudioState::Running, 0.25);
        assert!(rig.poll(4100).is_some());
        assert_eq!(rig.status(0.25).state, "Running");
    }

    #[test]
    fn audio_stale_levels_render_as_silence_after_one_second() {
        let mut rig = rig();
        rig.want(true, 0);
        rig.send(AudioState::Running, 0.5);
        assert!(rig.poll(0).is_some());
        assert!(rig.poll(999).is_some(), "held for up to 1 s");
        assert_eq!(rig.poll(1000), None);
        assert_eq!(rig.spawned(), 1, "stale levels alone do not restart");
    }

    #[test]
    fn audio_unavailable_device_is_reported_and_heartbeats_keep_the_helper() {
        let mut rig = rig();
        rig.want(true, 0);
        rig.beat(0, 10_000, AudioState::Unavailable);
        assert_eq!(rig.poll(10_100), None, "no levels without a device");
        let status = rig.status(0.0);
        assert_eq!(status.state, "Unavailable");
        assert!(
            status.error.contains("No audio output device"),
            "{}",
            status.error
        );
        assert_eq!(rig.spawned(), 1, "heartbeats keep the helper alive");
        rig.send(AudioState::Running, 0.5);
        assert!(rig.poll(10_200).is_some());
        assert_eq!(rig.status(0.5).error, "");
    }

    #[test]
    fn audio_helper_restarts_count_in_status() {
        let mut rig = rig();
        rig.want(true, 0);
        let mut bytes = Vec::new();
        AudioFrame {
            state: AudioState::Running,
            restarts: 2,
            ..Default::default()
        }
        .encode(&mut bytes);
        rig.queue.borrow_mut().push_back(bytes);
        rig.poll(10);
        assert_eq!(rig.status(0.0).restarts, 2);
    }

    #[test]
    fn audio_supervisor_can_move_to_a_runtime_thread() {
        fn send<T: Send>() {}
        send::<Supervisor>();
    }
}
