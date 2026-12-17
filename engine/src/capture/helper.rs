//! Capture helper loop and its recovery state machine.
//!
//! The loop never gives up: every failure releases what the failure invalidated, waits
//! (100 ms doubling to 2 s), and tries again, publishing a heartbeat at least every
//! 250 ms throughout so the engine can tell "recovering" from "hung".

use chroma_core::{
    Rgb,
    ipc::{CaptureState, GridFrame},
};
use std::time::{Duration, Instant};

/// Longest gap between two published frames.
pub const HEARTBEAT: Duration = Duration::from_millis(250);
/// 60 Hz cap on new pixel frames.
pub const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);
/// How often the helper checks that the engine still exists.
pub const ENGINE_CHECK: Duration = Duration::from_secs(1);
pub const BACKOFF_MIN: Duration = Duration::from_millis(100);
pub const BACKOFF_MAX: Duration = Duration::from_secs(2);
/// Consecutive transient faults after which the D3D device is recreated as well.
pub const ESCALATE_AFTER: u32 = 3;

/// Classified capture failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// `DXGI_ERROR_ACCESS_LOST`: mode change, fullscreen switch, desktop switch.
    AccessLost,
    /// `E_ACCESSDENIED` / `DXGI_ERROR_SESSION_DISCONNECTED`: secure desktop (UAC, lock).
    AccessDenied,
    /// `DXGI_ERROR_UNSUPPORTED`: current mode cannot be duplicated (often mid mode change).
    Unsupported,
    /// `DXGI_ERROR_NOT_CURRENTLY_AVAILABLE`: session limit of duplicating apps reached.
    NotAvailable,
    /// The display index no longer exists (unplugged, topology changed).
    OutputGone,
    /// Device removed, reset or hung, or a driver internal error.
    DeviceLost,
    /// The staging copy did not complete within the readback timeout.
    ReadbackTimeout,
    /// Anything else.
    Other,
}

impl Fault {
    #[cfg(test)]
    pub const ALL: [Fault; 8] = [
        Fault::AccessLost,
        Fault::AccessDenied,
        Fault::Unsupported,
        Fault::NotAvailable,
        Fault::OutputGone,
        Fault::DeviceLost,
        Fault::ReadbackTimeout,
        Fault::Other,
    ];

    /// Non-zero wire code (0 means "no fault").
    pub fn code(self) -> u32 {
        match self {
            Fault::AccessLost => 1,
            Fault::AccessDenied => 2,
            Fault::Unsupported => 3,
            Fault::NotAvailable => 4,
            Fault::OutputGone => 5,
            Fault::DeviceLost => 6,
            Fault::ReadbackTimeout => 7,
            Fault::Other => 8,
        }
    }

    pub fn from_code(code: u32) -> Option<Fault> {
        Some(match code {
            1 => Fault::AccessLost,
            2 => Fault::AccessDenied,
            3 => Fault::Unsupported,
            4 => Fault::NotAvailable,
            5 => Fault::OutputGone,
            6 => Fault::DeviceLost,
            7 => Fault::ReadbackTimeout,
            8 => Fault::Other,
            _ => return None,
        })
    }

    /// User-facing explanation shown in the Studio.
    pub fn message(self) -> &'static str {
        match self {
            Fault::AccessLost => "Display mode, fullscreen or desktop changed; reconnecting",
            Fault::AccessDenied => {
                "The secure desktop (UAC prompt or lock screen) is showing; waiting for it to close"
            }
            Fault::Unsupported => "The current display mode cannot be captured; retrying",
            Fault::NotAvailable => {
                "Windows' limit of screen-capture programs is reached (SignalRGB, G HUB screen \
                 sampling or a recorder may hold a slot); close one and capture resumes"
            }
            Fault::OutputGone => "The selected display is not connected; waiting for it",
            Fault::DeviceLost => "The graphics driver reset; recreating the capture device",
            Fault::ReadbackTimeout => {
                "The GPU did not answer in time; recreating the capture device"
            }
            Fault::Other => "Desktop duplication failed; retrying",
        }
    }
}

/// A failure with its classification and a diagnostic message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    pub fault: Fault,
    pub message: String,
}

impl Failure {
    pub fn new(fault: Fault, message: impl Into<String>) -> Self {
        Self {
            fault,
            message: message.into(),
        }
    }
}

/// What a failure invalidated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Release {
    /// Drop the duplication interface only; keep the D3D device.
    Duplication,
    /// Drop the duplication, all textures and the D3D device; re-enumerate on reopen.
    Device,
}

/// Seam between the loop and the platform capture API (ADR-003: DXGI today, maybe WGC).
pub trait FrameSource {
    /// Enumerates outputs, creates the device if needed and starts duplicating `display`.
    fn open(&mut self, display: usize) -> Result<(), Failure>;
    /// Waits up to `timeout` for a new desktop image. `Ok(true)` means `cells` now holds
    /// a fresh grid; `Ok(false)` means nothing new (timeout or pointer-only update).
    fn next(&mut self, timeout: Duration, cells: &mut [Rgb]) -> Result<bool, Failure>;
    /// Releases resources; the next call is `open`.
    fn release(&mut self, level: Release);
}

/// The helper's environment, faked in tests.
pub trait Host {
    fn now(&self) -> Instant;
    fn sleep(&mut self, duration: Duration);
    fn engine_alive(&mut self) -> bool;
    fn publish(&mut self, frame: &GridFrame, fault: Option<Fault>);
}

/// Action chosen for one failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub release: Release,
    pub state: CaptureState,
    pub delay: Duration,
}

/// Backoff and escalation across consecutive failures.
#[derive(Debug)]
pub struct Recovery {
    backoff: Duration,
    consecutive: u32,
}

impl Recovery {
    pub fn new() -> Self {
        Self {
            backoff: BACKOFF_MIN,
            consecutive: 0,
        }
    }

    pub fn fault(&mut self, fault: Fault) -> Plan {
        self.consecutive += 1;
        let (mut release, state) = match fault {
            Fault::AccessLost | Fault::Unsupported | Fault::Other => {
                (Release::Duplication, CaptureState::Recovering)
            }
            Fault::AccessDenied | Fault::NotAvailable => {
                (Release::Duplication, CaptureState::Unavailable)
            }
            Fault::OutputGone => (Release::Device, CaptureState::Unavailable),
            Fault::DeviceLost | Fault::ReadbackTimeout => {
                (Release::Device, CaptureState::Recovering)
            }
        };
        // A duplication that keeps failing right after it was recreated may sit on a
        // stale device (adapter reset without a device-removed report). External
        // conditions (secure desktop, slot limit, mode not supported) are not escalated.
        if self.consecutive >= ESCALATE_AFTER && matches!(fault, Fault::AccessLost | Fault::Other) {
            release = Release::Device;
        }
        // The slot limit only clears when another program exits: retry slowly.
        let delay = if fault == Fault::NotAvailable {
            BACKOFF_MAX
        } else {
            self.backoff
        };
        self.backoff = (self.backoff * 2).min(BACKOFF_MAX);
        Plan {
            release,
            state,
            delay,
        }
    }

    /// A new frame arrived: the next failure starts from the shortest delay again.
    pub fn healthy(&mut self) {
        self.backoff = BACKOFF_MIN;
        self.consecutive = 0;
    }
}

/// The helper's main loop.
pub struct Worker<S, H> {
    source: S,
    host: H,
    display: usize,
    frame: GridFrame,
    fault: Option<Fault>,
    recovery: Recovery,
    open: bool,
    started: Instant,
    last_publish: Instant,
    next_frame_at: Instant,
    next_engine_check: Instant,
}

impl<S: FrameSource, H: Host> Worker<S, H> {
    pub fn new(source: S, host: H, display: usize) -> Self {
        let now = host.now();
        Self {
            source,
            host,
            display,
            frame: GridFrame {
                display: display as u32,
                ..Default::default()
            },
            fault: None,
            recovery: Recovery::new(),
            open: false,
            started: now,
            last_publish: now,
            next_frame_at: now,
            next_engine_check: now + ENGINE_CHECK,
        }
    }

    /// Runs until the engine is gone. Returns the exit code.
    pub fn run(mut self) -> i32 {
        self.publish();
        while self.step() {}
        self.source.release(Release::Device);
        0
    }

    /// One iteration. Returns false when the helper should exit.
    pub fn step(&mut self) -> bool {
        let now = self.host.now();
        if now >= self.next_engine_check {
            if !self.host.engine_alive() {
                return false;
            }
            self.next_engine_check = now + ENGINE_CHECK;
        }
        if !self.open {
            match self.source.open(self.display) {
                Ok(()) => self.open = true,
                Err(failure) => {
                    self.fail(failure);
                    return true;
                }
            }
        }
        let now = self.host.now();
        if now < self.next_frame_at {
            self.host.sleep(self.next_frame_at - now);
        }
        let now = self.host.now();
        let timeout = (self.last_publish + HEARTBEAT).saturating_duration_since(now);
        match self.source.next(timeout, &mut self.frame.cells) {
            Ok(true) => {
                let now = self.host.now();
                // Token bucket: at most one frame per interval on average, one frame of
                // credit after an idle period.
                let floor = now.checked_sub(FRAME_INTERVAL).unwrap_or(now);
                self.next_frame_at = self.next_frame_at.max(floor) + FRAME_INTERVAL;
                self.frame.frame += 1;
                self.frame.state = CaptureState::Running;
                self.fault = None;
                self.recovery.healthy();
                self.publish();
            }
            Ok(false) => {
                // A reopened duplication that waits normally is healthy. With a grid from
                // before the reset the desktop is unchanged since then (DXGI reports any
                // change as a frame), so that grid is current again. Without one the
                // state stays Starting: there are no pixels yet (e.g. the display is off).
                if self.frame.state != CaptureState::Running && self.frame.frame > 0 {
                    self.frame.state = CaptureState::Running;
                    self.fault = None;
                    self.publish();
                } else if self.host.now() >= self.last_publish + HEARTBEAT {
                    self.publish();
                }
            }
            Err(failure) => self.fail(failure),
        }
        true
    }

    fn fail(&mut self, failure: Failure) {
        let plan = self.recovery.fault(failure.fault);
        self.source.release(plan.release);
        self.open = false;
        // Count a reset when a working capture breaks or the failure kind changes, not on
        // every retry of an ongoing condition (a lock screen can last hours).
        if self.fault != Some(failure.fault) {
            self.frame.resets = self.frame.resets.saturating_add(1);
        }
        self.fault = Some(failure.fault);
        self.frame.state = plan.state;
        self.publish();
        self.wait(plan.delay);
    }

    /// Sleeps for `delay` while keeping the heartbeat going.
    fn wait(&mut self, delay: Duration) {
        let deadline = self.host.now() + delay;
        loop {
            let now = self.host.now();
            if now >= deadline {
                break;
            }
            let due = self.last_publish + HEARTBEAT;
            self.host
                .sleep(deadline.min(due).saturating_duration_since(now));
            if self.host.now() >= due {
                self.publish();
            }
        }
    }

    fn publish(&mut self) {
        let now = self.host.now();
        self.frame.tick_ms = now.duration_since(self.started).as_millis() as u64;
        self.last_publish = now;
        self.host.publish(&self.frame, self.fault);
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};

    /// Shared fake clock: sleeping and blocking calls advance it.
    #[derive(Clone)]
    pub struct Clock(Rc<RefCell<Instant>>);

    impl Clock {
        pub fn new() -> Self {
            Self(Rc::new(RefCell::new(Instant::now())))
        }
        pub fn now(&self) -> Instant {
            *self.0.borrow()
        }
        pub fn advance(&self, by: Duration) {
            *self.0.borrow_mut() += by;
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct Published {
        at: Instant,
        tick_ms: u64,
        frame: u64,
        state: CaptureState,
        resets: u32,
        fault: Option<Fault>,
    }

    struct FakeHost {
        clock: Clock,
        engine: Rc<RefCell<bool>>,
        log: Rc<RefCell<Vec<Published>>>,
    }

    impl Host for FakeHost {
        fn now(&self) -> Instant {
            self.clock.now()
        }
        fn sleep(&mut self, duration: Duration) {
            self.clock.advance(duration);
        }
        fn engine_alive(&mut self) -> bool {
            *self.engine.borrow()
        }
        fn publish(&mut self, frame: &GridFrame, fault: Option<Fault>) {
            self.log.borrow_mut().push(Published {
                at: self.clock.now(),
                tick_ms: frame.tick_ms,
                frame: frame.frame,
                state: frame.state,
                resets: frame.resets,
                fault,
            });
        }
    }

    #[derive(Debug)]
    enum Step {
        /// `next` returns a frame after this much time.
        Frame(Duration),
        /// `next` times out (static desktop).
        Idle,
        /// `next` fails.
        Fail(Fault),
    }

    #[derive(Default)]
    struct Script {
        open: VecDeque<Result<(), Fault>>,
        next: VecDeque<Step>,
        opens: u32,
        releases: Vec<Release>,
        timeouts: Vec<Duration>,
    }

    struct FakeSource {
        clock: Clock,
        script: Rc<RefCell<Script>>,
    }

    impl FrameSource for FakeSource {
        fn open(&mut self, _display: usize) -> Result<(), Failure> {
            let mut script = self.script.borrow_mut();
            script.opens += 1;
            match script.open.pop_front().unwrap_or(Ok(())) {
                Ok(()) => Ok(()),
                Err(fault) => Err(Failure::new(fault, "scripted")),
            }
        }
        fn next(&mut self, timeout: Duration, cells: &mut [Rgb]) -> Result<bool, Failure> {
            let mut script = self.script.borrow_mut();
            script.timeouts.push(timeout);
            match script.next.pop_front().unwrap_or(Step::Idle) {
                Step::Frame(after) => {
                    self.clock.advance(after.min(timeout));
                    cells[0] = [9, 9, 9];
                    Ok(true)
                }
                Step::Idle => {
                    self.clock.advance(timeout);
                    Ok(false)
                }
                Step::Fail(fault) => Err(Failure::new(fault, "scripted")),
            }
        }
        fn release(&mut self, level: Release) {
            self.script.borrow_mut().releases.push(level);
        }
    }

    struct Rig {
        clock: Clock,
        engine: Rc<RefCell<bool>>,
        log: Rc<RefCell<Vec<Published>>>,
        script: Rc<RefCell<Script>>,
        worker: Worker<FakeSource, FakeHost>,
    }

    fn rig(open: Vec<Result<(), Fault>>, next: Vec<Step>) -> Rig {
        let clock = Clock::new();
        let engine = Rc::new(RefCell::new(true));
        let log = Rc::new(RefCell::new(Vec::new()));
        let script = Rc::new(RefCell::new(Script {
            open: open.into(),
            next: next.into(),
            ..Default::default()
        }));
        let host = FakeHost {
            clock: clock.clone(),
            engine: engine.clone(),
            log: log.clone(),
        };
        let source = FakeSource {
            clock: clock.clone(),
            script: script.clone(),
        };
        let worker = Worker::new(source, host, 0);
        Rig {
            clock,
            engine,
            log,
            script,
            worker,
        }
    }

    impl Rig {
        fn steps(&mut self, n: usize) {
            for _ in 0..n {
                assert!(self.worker.step());
            }
        }
        fn last(&self) -> Published {
            self.log
                .borrow()
                .last()
                .cloned()
                .expect("something published")
        }
    }

    #[test]
    fn each_fault_kind_maps_to_its_release_state_and_delay() {
        use CaptureState::*;
        use Release::*;
        for (fault, release, state, delay) in [
            (Fault::AccessLost, Duplication, Recovering, BACKOFF_MIN),
            (Fault::AccessDenied, Duplication, Unavailable, BACKOFF_MIN),
            (Fault::Unsupported, Duplication, Recovering, BACKOFF_MIN),
            (Fault::NotAvailable, Duplication, Unavailable, BACKOFF_MAX),
            (Fault::OutputGone, Device, Unavailable, BACKOFF_MIN),
            (Fault::DeviceLost, Device, Recovering, BACKOFF_MIN),
            (Fault::ReadbackTimeout, Device, Recovering, BACKOFF_MIN),
            (Fault::Other, Duplication, Recovering, BACKOFF_MIN),
        ] {
            let plan = Recovery::new().fault(fault);
            assert_eq!(
                plan,
                Plan {
                    release,
                    state,
                    delay
                },
                "{fault:?}"
            );
        }
    }

    #[test]
    fn backoff_doubles_to_two_seconds_forever_and_resets_on_a_frame() {
        let mut recovery = Recovery::new();
        let delays: Vec<u64> = (0..8)
            .map(|_| recovery.fault(Fault::Unsupported).delay.as_millis() as u64)
            .collect();
        assert_eq!(delays, [100, 200, 400, 800, 1600, 2000, 2000, 2000]);
        recovery.healthy();
        assert_eq!(recovery.fault(Fault::Unsupported).delay, BACKOFF_MIN);
    }

    #[test]
    fn repeated_access_lost_escalates_to_device_recreation_but_external_conditions_do_not() {
        let mut recovery = Recovery::new();
        let releases: Vec<Release> = (0..4)
            .map(|_| recovery.fault(Fault::AccessLost).release)
            .collect();
        assert_eq!(
            releases,
            [
                Release::Duplication,
                Release::Duplication,
                Release::Device,
                Release::Device
            ]
        );
        for fault in [Fault::AccessDenied, Fault::NotAvailable, Fault::Unsupported] {
            let mut recovery = Recovery::new();
            for _ in 0..10 {
                assert_eq!(recovery.fault(fault).release, Release::Duplication);
            }
        }
    }

    #[test]
    fn frames_publish_running_and_static_desktop_still_heartbeats() {
        let mut rig = rig(vec![], vec![Step::Frame(Duration::from_millis(5))]);
        rig.steps(1);
        let first = rig.last();
        assert_eq!(
            (first.frame, first.state, first.fault),
            (1, CaptureState::Running, None)
        );
        // Static desktop for 3 s: heartbeats only, same frame number, tick advancing.
        let start = rig.clock.now();
        while rig.clock.now() < start + Duration::from_secs(3) {
            rig.steps(1);
        }
        let log = rig.log.borrow();
        let beats: Vec<_> = log.iter().filter(|p| p.at > start).collect();
        assert!(beats.len() >= 12, "{} heartbeats in 3 s", beats.len());
        assert!(
            beats
                .iter()
                .all(|p| p.frame == 1 && p.state == CaptureState::Running)
        );
        let mut previous = first.at;
        for beat in &beats {
            assert!(
                beat.at - previous <= HEARTBEAT,
                "gap {:?}",
                beat.at - previous
            );
            previous = beat.at;
        }
        assert!(beats.windows(2).all(|w| w[1].tick_ms > w[0].tick_ms));
        // AcquireNextFrame is a blocking wait, never a 0-timeout poll on a static desktop
        // (the second call is shortened by the 60 Hz pause after the first frame).
        let timeouts = &rig.script.borrow().timeouts;
        assert!(
            timeouts[2..]
                .iter()
                .all(|t| *t >= HEARTBEAT - Duration::from_millis(1))
        );
    }

    #[test]
    fn new_frames_are_capped_at_sixty_hertz() {
        // The source could deliver a frame every millisecond (high refresh, busy screen).
        let mut rig = rig(
            vec![],
            (0..400)
                .map(|_| Step::Frame(Duration::from_millis(1)))
                .collect(),
        );
        let start = rig.clock.now();
        rig.steps(400);
        let elapsed = rig.clock.now() - start;
        let frames = rig.last().frame as f64;
        let rate = frames / elapsed.as_secs_f64();
        assert!(rate <= 61.0 && rate > 55.0, "{rate} Hz");
    }

    #[test]
    fn access_lost_releases_duplication_reopens_and_counts_a_reset() {
        let mut rig = rig(
            vec![],
            vec![
                Step::Frame(Duration::ZERO),
                Step::Fail(Fault::AccessLost),
                Step::Frame(Duration::ZERO),
            ],
        );
        rig.steps(2);
        let failed = rig.last();
        assert_eq!(failed.state, CaptureState::Recovering);
        assert_eq!(failed.fault, Some(Fault::AccessLost));
        assert_eq!(failed.resets, 1);
        assert_eq!(rig.script.borrow().releases, [Release::Duplication]);
        rig.steps(1);
        let back = rig.last();
        assert_eq!(
            (back.state, back.frame, back.fault),
            (CaptureState::Running, 2, None)
        );
        assert_eq!(rig.script.borrow().opens, 2);
    }

    #[test]
    fn secure_desktop_waits_as_unavailable_with_heartbeats_and_one_reset() {
        // UAC prompt: the duplication is lost, then reopening is denied for a while.
        let denied = vec![Err(Fault::AccessDenied); 6];
        let mut opens = vec![Ok(())];
        opens.extend(denied);
        let mut rig = rig(
            opens,
            vec![
                Step::Frame(Duration::ZERO),
                Step::Fail(Fault::AccessLost),
                Step::Frame(Duration::ZERO),
            ],
        );
        rig.steps(9);
        let log = rig.log.borrow().clone();
        let unavailable: Vec<_> = log
            .iter()
            .filter(|p| p.fault == Some(Fault::AccessDenied))
            .collect();
        assert!(!unavailable.is_empty());
        assert!(
            unavailable
                .iter()
                .all(|p| p.state == CaptureState::Unavailable)
        );
        // AccessLost then AccessDenied: two resets, not one per retry.
        assert_eq!(log.last().unwrap().resets, 2);
        for pair in log.windows(2) {
            assert!(pair[1].at - pair[0].at <= HEARTBEAT);
        }
        assert_eq!(rig.last().state, CaptureState::Running);
    }

    #[test]
    fn session_limit_is_unavailable_and_retries_slowly() {
        let mut rig = rig(vec![Err(Fault::NotAvailable); 3], vec![]);
        let start = rig.clock.now();
        rig.steps(3);
        assert_eq!(rig.script.borrow().opens, 3);
        // Three attempts, each followed by a 2 s wait.
        assert!(rig.clock.now() - start >= BACKOFF_MAX * 3);
        let last = rig.last();
        assert_eq!(last.state, CaptureState::Unavailable);
        assert_eq!(last.fault, Some(Fault::NotAvailable));
        assert_eq!(last.resets, 1);
    }

    #[test]
    fn reopened_duplication_on_an_unchanged_desktop_is_running_again() {
        let mut rig = rig(
            vec![],
            vec![
                Step::Frame(Duration::ZERO),
                Step::Fail(Fault::AccessLost),
                Step::Idle,
            ],
        );
        rig.steps(3);
        let last = rig.last();
        assert_eq!(
            (last.state, last.frame, last.fault),
            (CaptureState::Running, 1, None)
        );
        assert_eq!(last.resets, 1);
    }

    #[test]
    fn a_helper_without_pixels_stays_starting_while_the_desktop_is_dark() {
        let mut rig = rig(vec![], vec![]);
        rig.steps(8);
        let last = rig.last();
        assert_eq!(
            (last.state, last.frame, last.resets),
            (CaptureState::Starting, 0, 0)
        );
    }

    #[test]
    fn unsupported_mode_change_retries_with_growing_backoff() {
        let mut rig = rig(
            vec![Err(Fault::Unsupported); 4],
            vec![Step::Frame(Duration::ZERO)],
        );
        let mut attempts = Vec::new();
        for _ in 0..5 {
            attempts.push(rig.clock.now());
            rig.steps(1);
        }
        let gaps: Vec<u64> = attempts
            .windows(2)
            .map(|w| (w[1] - w[0]).as_millis() as u64)
            .collect();
        assert_eq!(gaps, [100, 200, 400, 800]);
        assert_eq!(rig.last().state, CaptureState::Running);
        assert!(
            rig.script
                .borrow()
                .releases
                .iter()
                .all(|r| *r == Release::Duplication)
        );
    }

    #[test]
    fn device_lost_and_readback_timeout_recreate_the_device() {
        for fault in [Fault::DeviceLost, Fault::ReadbackTimeout] {
            let mut rig = rig(
                vec![],
                vec![
                    Step::Frame(Duration::ZERO),
                    Step::Fail(fault),
                    Step::Frame(Duration::ZERO),
                ],
            );
            rig.steps(3);
            assert_eq!(rig.script.borrow().releases, [Release::Device]);
            assert_eq!(rig.script.borrow().opens, 2);
            assert_eq!(rig.last().state, CaptureState::Running);
            assert_eq!(rig.last().resets, 1);
        }
    }

    #[test]
    fn unplugged_display_is_unavailable_until_it_returns() {
        let mut rig = rig(
            vec![Ok(()), Err(Fault::OutputGone), Err(Fault::OutputGone)],
            vec![
                Step::Frame(Duration::ZERO),
                Step::Fail(Fault::AccessLost),
                Step::Frame(Duration::ZERO),
            ],
        );
        rig.steps(3);
        assert_eq!(rig.last().state, CaptureState::Unavailable);
        assert_eq!(rig.last().fault, Some(Fault::OutputGone));
        assert!(rig.script.borrow().releases.contains(&Release::Device));
        rig.steps(2);
        assert_eq!(rig.last().state, CaptureState::Running);
        assert_eq!(rig.script.borrow().opens, 4);
    }

    #[test]
    fn exits_within_about_a_second_of_the_engine_going_away() {
        let mut rig = rig(vec![], vec![]);
        assert!(rig.worker.step());
        *rig.engine.borrow_mut() = false;
        let gone = rig.clock.now();
        let mut steps = 0;
        while rig.worker.step() {
            steps += 1;
            assert!(steps < 100);
        }
        assert!(rig.clock.now() - gone <= ENGINE_CHECK + HEARTBEAT);
    }
}
