//! Engine runtime: one worker thread per device, a control loop for IPC, hot-plug,
//! resume and capture, and status publishing (docs/DECISIONS.md ADR-004/007/008).

use crate::{
    audio, capture,
    devices::{self, Candidate, Fault, IoMode, asus_atk::BoardSwitch, smbus::BusError},
    inputs::Inputs,
    sys,
};
use chroma_core::{
    Audio, Config, Control, DeviceInfo, DeviceSettings, DeviceState, DeviceStatus, Effect, Frame,
    Inventory, KeyEvent, NeedsMsg, Override, Programs, Rgb, Scene, Status,
    bus::{Event, Instance},
    ipc,
    screen::{Follower, Motion, Pictures},
};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Condvar, Mutex, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

/// Frames are re-sent at least this often so lighting self-heals after another program
/// or the firmware overwrote it.
const KEEPALIVE: Duration = Duration::from_secs(2);
const FRAME: Duration = Duration::from_micros(16_667);
const RESCAN_DEBOUNCE: Duration = Duration::from_millis(500);

pub struct Options {
    pub mode: IoMode,
    /// Forces an effect regardless of settings (bring-up and benchmarks).
    pub effect: Option<Effect>,
}

/// State shared between the control loop and device workers.
struct Shared {
    start: Instant,
    scene: RwLock<Arc<Scene>>,
    /// The scene's effect resolved once per change; workers only sample it.
    program: RwLock<Arc<Programs>>,
    /// Key presses (canvas positions) and music levels, swapped in by the control thread.
    inputs: RwLock<Arc<FrameInputs>>,
    enabled: AtomicBool,
    generation: Mutex<u64>,
    changed: Condvar,
    picture: RwLock<Picture>,
    /// Bumped on resume/recover: workers re-run `init`.
    reinit: AtomicU64,
    stop: AtomicBool,
    /// Power saver: workers lower their frame rate (owner option for slower PCs).
    saver: AtomicBool,
    /// The system is going to sleep: workers show black until resume (ADR-025).
    suspended: AtomicBool,
}

/// Shortest time between frames for a device: its own limit, 60 Hz, or the power saver
/// rate (memory at half of it, since its bus time is the costly part).
fn frame_interval(own: Duration, kind: chroma_core::Kind, saver: bool) -> Duration {
    let floor = if !saver {
        FRAME
    } else if kind == chroma_core::Kind::Memory {
        Duration::from_millis(chroma_core::SAVER_FRAME_MS * 2)
    } else {
        Duration::from_millis(chroma_core::SAVER_FRAME_MS)
    };
    own.max(floor)
}

/// What the capture helper delivered.
#[derive(Default)]
struct Picture {
    /// Latest fresh screen grid; empty when capture is off or stale.
    grid: Vec<Rgb>,
    /// The last few of them, ready for area averages.
    recent: Pictures,
}

/// Per-frame inputs other than the clock and the screen grid.
#[derive(Default)]
struct FrameInputs {
    keys: Vec<KeyEvent>,
    audio: Audio,
}

impl Shared {
    fn new(scene: Scene, enabled: bool, saver: bool) -> Self {
        Self {
            start: Instant::now(),
            program: RwLock::new(Arc::new(scene.programs())),
            inputs: RwLock::new(Arc::new(FrameInputs::default())),
            scene: RwLock::new(Arc::new(scene)),
            enabled: AtomicBool::new(enabled),
            generation: Mutex::new(0),
            changed: Condvar::new(),
            picture: RwLock::new(Picture::default()),
            reinit: AtomicU64::new(0),
            saver: AtomicBool::new(saver),
            suspended: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        }
    }

    /// Takes in the newest screen grid (empty: no fresh one) and wakes the workers when
    /// the picture differs.
    fn set_grid(&self, cells: &[Rgb]) {
        if self.picture.read().unwrap().grid == cells {
            return;
        }
        {
            let mut picture = self.picture.write().unwrap();
            picture.grid.clear();
            picture.grid.extend_from_slice(cells);
            picture.recent.push(Instant::now(), cells);
        }
        self.notify();
    }

    fn notify(&self) {
        *self.generation.lock().unwrap() += 1;
        self.changed.notify_all();
    }

    fn generation(&self) -> u64 {
        *self.generation.lock().unwrap()
    }

    /// Sleeps until the scene changes or `timeout` passes.
    fn wait_change(&self, seen: u64, timeout: Duration) {
        let guard = self.generation.lock().unwrap();
        let _ = self
            .changed
            .wait_timeout_while(guard, timeout, |g| *g == seen && !self.stop.load(Relaxed));
    }
}

struct Report {
    status: DeviceStatus,
    info: Option<DeviceInfo>,
    info_seq: u64,
}

/// How long a worker keeps trying to write to a device that recovers by itself
/// ([`devices::Device::recovers`]) before it is closed and reopened.
#[derive(Default)]
struct Patience {
    since: Option<Instant>,
    faults: u32,
}

impl Patience {
    /// Another program may hold a shared bus this long (a full sensor sweep).
    const BUSY: Duration = Duration::from_secs(10);
    /// Failed transfers in a row that are put down to noise.
    const FAULTS: u32 = 5;
    /// Pause before the next try.
    const PAUSE: Duration = Duration::from_millis(100);

    fn allows(&mut self, fault: &Fault, now: Instant) -> bool {
        let since = *self.since.get_or_insert(now);
        if *fault != Fault::Busy {
            self.faults += 1;
        }
        self.faults <= Self::FAULTS && now.duration_since(since) < Self::BUSY
    }

    fn worked(&mut self) {
        *self = Self::default();
    }

    /// [`devices::Device::init`] with the same patience.
    fn init(
        &mut self,
        device: &mut dyn devices::Device,
        stop: impl Fn() -> bool,
    ) -> Result<(), Fault> {
        loop {
            match device.init() {
                Err(fault)
                    if device.recovers(&fault)
                        && self.allows(&fault, Instant::now())
                        && !stop() =>
                {
                    thread::sleep(Self::PAUSE);
                }
                Err(fault) => return Err(fault),
                Ok(()) => {
                    self.worked();
                    return Ok(());
                }
            }
        }
    }
}

struct Worker {
    stop: Arc<AtomicBool>,
    report: Arc<Mutex<Report>>,
    handle: JoinHandle<Option<Fault>>,
    started: Instant,
    /// Backoff and layout carried over from the retry that started this worker.
    previous_backoff: Option<Duration>,
    previous_error: String,
    previous_info: Option<DeviceInfo>,
}

/// A worker that ran this long without faulting starts its next backoff from scratch.
const HEALTHY_RUN: Duration = Duration::from_secs(60);

/// Reopen bookkeeping for a device that is not currently running.
struct Retry {
    due: Instant,
    backoff: Duration,
    status: DeviceStatus,
    /// Last known layout, kept so the device stays on the studio canvas while it
    /// recovers.
    info: Option<DeviceInfo>,
}

fn run_worker(
    candidate: Candidate,
    mode: IoMode,
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    report: Arc<Mutex<Report>>,
) -> Option<Fault> {
    let key = candidate.key.clone();
    let device = match candidate.open(mode) {
        Ok(device) => device,
        Err(fault) => return Some(fault),
    };
    drop(candidate);
    drive(&key, device, &shared, &stop, &report)
}

/// Lights one open device until it is stopped (`None`) or fails.
fn drive(
    key: &str,
    mut device: Box<dyn devices::Device>,
    shared: &Shared,
    stop: &AtomicBool,
    report: &Mutex<Report>,
) -> Option<Fault> {
    let mut settings = shared.scene.read().unwrap().device_settings(key);
    device.configure(&settings);
    let mut info = device.info();
    let set_info = |info: &DeviceInfo| {
        let mut r = report.lock().unwrap();
        r.info = Some(info.clone());
        r.info_seq += 1;
    };
    set_info(&info);
    let stopping = || stop.load(Relaxed) || shared.stop.load(Relaxed);
    let mut patience = Patience::default();
    // Read before `init`: a request that arrives meanwhile still counts.
    let mut reinit_seen = shared.reinit.load(Relaxed);
    if let Err(fault) = patience.init(&mut *device, stopping) {
        return Some(fault);
    }
    let mut frame: Vec<Rgb> = Vec::with_capacity(info.led_count());
    let mut sent: Vec<Rgb> = Vec::new();
    let mut follower = Follower::default();
    // Colour and screen area of every light, for the scene the areas were made for.
    let (mut lights, mut areas) = (Vec::new(), Vec::new());
    let mut areas_of: Option<Arc<Scene>> = None;
    let mut pictures_seen = 0;
    let mut last_write: Option<Instant> = None;
    // Start of the last frame that was written; the pace counts from here because some
    // devices take most of their interval to accept a write.
    let mut pace = Instant::now();
    let (mut frames, mut window_frames, mut window) = (0u64, 0u32, Instant::now());

    loop {
        if stopping() {
            device.release();
            return None;
        }
        let tick = Instant::now();
        let generation = shared.generation();
        let scene = shared.scene.read().unwrap().clone();
        let programs = shared.program.read().unwrap().clone();
        let program = programs.for_device(key);
        let extra = shared.inputs.read().unwrap().clone();
        let current = scene.devices.get(key);
        if current.unwrap_or(&DeviceSettings::default()) != &settings {
            settings = current.cloned().unwrap_or_default();
            if device.configure(&settings) {
                info = device.info();
                set_info(&info);
                areas_of = None;
                sent.clear();
            }
        }
        let reinit = shared.reinit.load(Relaxed);
        if reinit != reinit_seen {
            reinit_seen = reinit;
            if let Err(fault) = patience.init(&mut *device, stopping) {
                return Some(fault);
            }
            sent.clear();
        }

        let enabled = shared.enabled.load(Relaxed) && !shared.suspended.load(Relaxed);
        let interval = frame_interval(device.min_interval(), info.kind, shared.saver.load(Relaxed));
        let mut settled = true;
        if enabled && program.needs().screen {
            let motion = Motion {
                smoothing_ms: scene.smoothing_ms,
                guard: scene.flicker_guard,
            };
            let picture = shared.picture.read().unwrap();
            let count = picture.recent.count();
            if areas_of.as_ref().is_none_or(|s| !Arc::ptr_eq(s, &scene)) {
                scene.screen_areas(&info, &mut areas);
                areas_of = Some(scene.clone());
                // Look at the newest picture again with the new areas.
                pictures_seen = pictures_seen.min(count.saturating_sub(1));
            }
            for (at, sums) in picture.recent.since(pictures_seen) {
                follower.feed(at, motion, areas.iter().map(|area| sums.mean(*area)));
            }
            pictures_seen = count;
            drop(picture);
            let ahead = interval.as_secs_f32() / 2.0;
            settled = follower.look(Instant::now(), ahead, motion, &mut lights);
        } else if pictures_seen != u64::MAX {
            areas_of = None;
            follower.reset();
            lights.clear();
            // Later, start from the picture of that moment.
            pictures_seen = u64::MAX;
        }
        let input = Frame {
            lights: &lights,
            keys: &extra.keys,
            audio: extra.audio,
            ..Frame::at(chroma_core::clock_secs(), chroma_core::now_ms())
        };
        let animated = enabled && settings.enabled && program.animated(&input);
        if enabled {
            scene.render(&info, program, &input, &mut frame);
        } else {
            frame.clear();
            frame.resize(info.led_count(), [0; 3]);
        }
        chroma_core::apply_part_output(&info, &settings, &mut frame);
        // At rest nothing changes until a new scene, screen grid, key press or sound,
        // and each of those wakes the worker.
        let moving = animated || !settled;

        let due = last_write.is_none_or(|t| t.elapsed() >= KEEPALIVE);
        if frame != sent || due {
            if let Err(fault) = device.write(&frame) {
                if device.recovers(&fault) && patience.allows(&fault, Instant::now()) {
                    sent.clear();
                    thread::sleep(Patience::PAUSE);
                    continue;
                }
                return Some(fault);
            }
            patience.worked();
            sent.clone_from(&frame);
            last_write = Some(Instant::now());
            pace = tick;
            frames += 1;
            window_frames += 1;
        }
        if window.elapsed() >= Duration::from_secs(1) || frames == 1 {
            let mut r = report.lock().unwrap();
            r.status.frames = frames;
            r.status.hz = window_frames as f32 / window.elapsed().as_secs_f32().max(0.001);
            r.status.state = if !settings.enabled {
                DeviceState::Disabled
            } else {
                DeviceState::Active
            };
            r.status.error.clear();
            window_frames = 0;
            window = Instant::now();
        }

        let next = if moving {
            tick + interval
        } else {
            let until_keepalive =
                KEEPALIVE.saturating_sub(last_write.map_or(KEEPALIVE, |t| t.elapsed()));
            shared.wait_change(generation, until_keepalive.max(Duration::from_millis(5)));
            // Changes in quick succession (a dragged slider, a video) keep the pace too.
            pace + interval
        };
        thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

/// Further looks for memory while the bus is too busy or its driver not up yet: after
/// 5 s, doubling to a minute. Scans for other reasons do not count.
#[derive(Default)]
struct MemoryRetry {
    tries: u32,
    due: Option<Instant>,
}

impl MemoryRetry {
    /// Failed looks after which the user is told.
    const WARN_AFTER: u32 = 5;
    /// Looks after which only a device change or resume starts another one.
    const TRIES: u32 = 20;

    /// Called after every scan. Returns true once, when it is time to tell the user.
    fn scanned(&mut self, pending: bool, now: Instant) -> bool {
        if !pending {
            *self = Self::default();
            return false;
        }
        match self.due {
            Some(due) if now < due => return false,
            Some(_) => self.tries += 1,
            None if self.tries >= Self::TRIES => return false,
            None => {}
        }
        let wait = Duration::from_secs(5 << self.tries.min(4)).min(Duration::from_secs(60));
        self.due = (self.tries < Self::TRIES).then(|| now + wait);
        self.tries == Self::WARN_AFTER
    }
}

const MEMORY_OFF: &str = "Memory lighting is off: ";

fn memory_off(why: &str) -> String {
    format!("{MEMORY_OFF}{why}")
}

fn fault_state(fault: &Fault) -> DeviceState {
    match fault {
        Fault::Gone => DeviceState::Gone,
        Fault::Busy => DeviceState::Busy,
        Fault::Rejected(_) => DeviceState::Rejected,
        Fault::Timeout | Fault::Io(_) => DeviceState::Error,
    }
}

fn next_backoff(fault: &Fault, previous: Option<Duration>) -> Duration {
    let (start, cap) = match fault {
        Fault::Busy => (Duration::from_secs(2), Duration::from_secs(30)),
        Fault::Gone => (Duration::from_secs(2), Duration::from_secs(10)),
        // Usually a firmware or model this version does not know, but a reply lost while
        // the device was starting looks the same, so it is asked again now and then.
        Fault::Rejected(_) => (Duration::from_secs(30), Duration::from_secs(600)),
        _ => (Duration::from_millis(250), Duration::from_secs(8)),
    };
    previous.map_or(start, |p| (p * 2).clamp(start, cap))
}

pub struct Engine {
    opts: Options,
    shared: Arc<Shared>,
    workers: BTreeMap<String, Worker>,
    retries: BTreeMap<String, Retry>,
    names: BTreeMap<String, String>,
    log: sys::Log,
    warnings: Vec<String>,
    inventory: Inventory,
    inventory_dirty: bool,
    control_revision: u64,
    /// The user's scene and switch from the last `Control` (or settings at start).
    user: (Scene, bool),
    /// Automation from the agent, composed over `user` (ADR-016).
    overlay: Override,
    experimental: bool,
    /// Result of the motherboard switch check that runs beside the start.
    board: Option<mpsc::Receiver<Result<BoardSwitch, String>>>,
}

pub fn run(opts: Options) -> i32 {
    let _instance = match Instance::acquire(ipc::ROLE_ENGINE) {
        Ok(instance) => instance,
        Err(_) => return 0,
    };
    let log = sys::Log::new();
    log.write(&format!(
        "engine {} starting (mode {:?})",
        env!("CARGO_PKG_VERSION"),
        opts.mode
    ));
    match Engine::new(opts, log) {
        Ok(mut engine) => engine.run(),
        Err(error) => {
            sys::Log::new().write(&format!("startup failed: {error}"));
            1
        }
    }
}

impl Engine {
    fn new(opts: Options, log: sys::Log) -> std::io::Result<Self> {
        let mut warnings = Vec::new();
        if opts.mode == IoMode::Hardware {
            match devices::memory_bus() {
                Ok(bus) => log.write(&format!("memory lighting bus: {bus}")),
                Err(BusError::Unavailable(why)) => warnings.push(memory_off(&why)),
                Err(BusError::Transient(why)) => {
                    log.write(&format!("memory lighting bus not ready: {why}"))
                }
                Err(BusError::Absent) => {}
            }
        }
        let loaded = chroma_core::load();
        // Unreadable settings must not switch the board on against the user's choice.
        let board_switch = loaded.as_ref().is_ok_and(|c| c.asus_board_switch);
        let cfg = loaded.unwrap_or_else(|error| {
            warnings.push(format!(
                "Settings could not be read ({error}); using defaults"
            ));
            Config::default()
        });
        // Armoury Crate can leave the board's RGB power switch off, which keeps the logo
        // and every header dark for any program. Only ever switched on.
        let board = (opts.mode == IoMode::Hardware && board_switch)
            .then(devices::asus_atk::ensure_in_background);
        let mut scene = cfg.scene.clone();
        if let Some(effect) = opts.effect {
            scene.effect = effect;
        }
        let shared = Arc::new(Shared::new(scene, cfg.enabled, cfg.power_saver));
        Ok(Self {
            opts,
            shared,
            workers: BTreeMap::new(),
            retries: BTreeMap::new(),
            names: BTreeMap::new(),
            log,
            warnings,
            inventory: Inventory::default(),
            inventory_dirty: true,
            control_revision: cfg.revision,
            user: (cfg.scene, cfg.enabled),
            overlay: Override::default(),
            experimental: cfg.experimental_devices,
            board,
        })
    }

    /// Handles the motherboard switch check once it has finished.
    fn check_board(&mut self) {
        let Some(Ok(result)) = self.board.as_ref().map(|rx| rx.try_recv()) else {
            return;
        };
        self.board = None;
        match result {
            Ok(BoardSwitch::TurnedOn) => {
                self.log
                    .write("motherboard RGB LED switch was off; turned it on");
                // The controller was without power: enter direct mode again.
                self.shared.reinit.fetch_add(1, Relaxed);
                self.shared.notify();
            }
            Ok(BoardSwitch::On) => {}
            Err(why) => self
                .log
                .write(&format!("motherboard RGB LED switch: {why}")),
        }
    }

    /// Publishes the user's scene with any override composed over it.
    fn apply_effective(&mut self) {
        let (mut scene, enabled) = self.overlay.compose(&self.user.0, self.user.1);
        if let Some(effect) = self.opts.effect {
            scene.effect = effect;
        }
        *self.shared.program.write().unwrap() = Arc::new(scene.programs());
        *self.shared.scene.write().unwrap() = Arc::new(scene);
        self.shared.enabled.store(enabled, Relaxed);
        self.shared.notify();
    }

    fn set_inputs(&self, keys: Option<Vec<KeyEvent>>, audio: Option<Audio>) {
        let mut slot = self.shared.inputs.write().unwrap();
        let current = &**slot;
        let next = FrameInputs {
            keys: keys.unwrap_or_else(|| current.keys.clone()),
            audio: audio.unwrap_or(current.audio),
        };
        *slot = Arc::new(next);
    }

    fn warn(&mut self, message: String) {
        self.log.write(&message);
        self.warnings.push(message);
        if self.warnings.len() > 8 {
            self.warnings.remove(0);
        }
    }

    fn apply_control(&mut self, control: Control) {
        if control.revision < self.control_revision || control.scene.validate().is_err() {
            return;
        }
        self.control_revision = control.revision;
        self.shared.saver.store(control.power_saver, Relaxed);
        if control.experimental != self.experimental {
            self.experimental = control.experimental;
            let _ = ipc::signal(ipc::EVENT_RESCAN);
        }
        self.user = (control.scene, control.enabled);
        self.apply_effective();
    }

    fn run(&mut self) -> i32 {
        let events = (|| -> std::io::Result<_> {
            Ok([
                Event::open(ipc::EVENT_WAKE)?,
                Event::open(ipc::EVENT_STOP)?,
                Event::open(ipc::EVENT_RESCAN)?,
                Event::open(ipc::EVENT_RECOVER)?,
                Event::open(ipc::EVENT_GRID)?,
                Event::open(ipc::EVENT_AUDIO)?,
            ])
        })();
        let channels = (|| -> std::io::Result<_> {
            Ok((
                ipc::channel(ipc::STATUS)?,
                ipc::channel(ipc::INVENTORY)?,
                ipc::channel(ipc::CONTROL)?,
            ))
        })();
        let (Ok(events), Ok((mut status_ch, mut inventory_ch, mut control_ch)), Ok(mut inputs)) =
            (events, channels, Inputs::open())
        else {
            self.log.write("cannot create IPC objects");
            return 1;
        };
        let mut scratch = Vec::with_capacity(16 * 1024);

        // A studio that started first may hold a newer live scene than settings.json.
        if let Some(control) = ipc::peek_json::<Control>(&control_ch, &mut scratch) {
            self.apply_control(control);
        }
        let _ = control_ch.read_new(&mut scratch);

        let resume = Arc::clone(&self.shared);
        let suspend = Arc::clone(&self.shared);
        let (_notifications, notify_warnings) = sys::subscribe(
            Box::new(|| {
                let _ = ipc::signal(ipc::EVENT_RESCAN);
            }),
            Box::new(move || {
                resume.suspended.store(false, Relaxed);
                let _ = ipc::signal(ipc::EVENT_RECOVER);
            }),
            Box::new(move || {
                // Black before sleep; the system allows a moment for this callback.
                suspend.suspended.store(true, Relaxed);
                suspend.notify();
                thread::sleep(Duration::from_millis(250));
            }),
        );
        for warning in notify_warnings {
            self.warn(warning);
        }

        let mut supervisor = capture::Supervisor::new();
        let mut music = audio::Supervisor::new();
        let mut meter = sys::Meter::new();
        let mut displays = capture::displays();
        let mut displays_at = Instant::now();
        let mut agent_checked = Instant::now();
        let mut rescan_at = Some(Instant::now());
        let mut last_status = Instant::now() - Duration::from_secs(1);
        let mut last_meter = Instant::now();
        let mut studio_checked = Instant::now() - Duration::from_secs(1);
        let mut studio_open = false;
        let mut memory = MemoryRetry::default();
        let mut heard = chroma_core::effect::Audio::default();
        // Any message may come from someone waiting for a status (`--status`).
        let mut status_wanted = false;
        let [wake, stop, rescan, recover, new_grid, new_audio] = &events;

        loop {
            let enabled = self.shared.enabled.load(Relaxed);
            let needs = self.shared.program.read().unwrap().needs();
            let screen = enabled && needs.screen;
            let listening = enabled && needs.audio;
            // The helpers signal new pixels and levels, so this only paces housekeeping;
            // it stays well below the age at which a helper counts as stale.
            let mut timeout = Duration::from_millis(if studio_open {
                100
            } else if screen || listening {
                250
            } else {
                1000
            });
            let retries = self.retries.values().map(|r| r.due);
            let pending = retries.chain(rescan_at).chain(memory.due).min();
            if let Some(due) = pending {
                timeout = timeout.min(due.saturating_duration_since(Instant::now()));
            }

            let waits = [
                wake,
                stop,
                rescan,
                recover,
                &inputs.input_event,
                &inputs.override_event,
                new_grid,
                new_audio,
            ];
            match Event::wait_any(&waits, timeout.as_millis() as u32) {
                // Control and inputs are polled below on every pass, so a read that lost
                // the lock race is picked up on the next one.
                Some(0) => status_wanted = true,
                Some(1) => break,
                Some(2) => {
                    let due = Instant::now() + RESCAN_DEBOUNCE;
                    rescan_at = Some(rescan_at.map_or(due, |r| r.min(due)));
                    memory = MemoryRetry::default();
                    devices::look_for_memory_again();
                    for retry in self.retries.values_mut() {
                        retry.due = retry.due.min(due);
                    }
                }
                Some(3) => {
                    self.log.write("recover requested (resume or user)");
                    self.shared.reinit.fetch_add(1, Relaxed);
                    self.shared.notify();
                    for retry in self.retries.values_mut() {
                        retry.due = Instant::now();
                    }
                    rescan_at = Some(Instant::now());
                    memory = MemoryRetry::default();
                    devices::look_for_memory_again();
                    supervisor.restart();
                    music.restart();
                }
                _ => {}
            }

            // The studio and (with no studio open) the agent both send Control.
            if let Some(control) = ipc::recv_json::<Control>(&mut control_ch, &mut scratch) {
                self.apply_control(control);
            }
            if let Some(overlay) = inputs.override_changed()
                && overlay != self.overlay
            {
                if overlay.reason != self.overlay.reason {
                    self.log.write(&format!(
                        "automation: {}",
                        if overlay.is_active() {
                            "override on"
                        } else {
                            "cleared"
                        }
                    ));
                }
                self.overlay = overlay;
                self.apply_effective();
            }
            // An override belongs to the tray agent: if it died, drop the override so
            // the lights never stay dimmed or off with nobody left to clear them.
            if self.overlay.is_active() && agent_checked.elapsed() >= Duration::from_secs(2) {
                agent_checked = Instant::now();
                if !ipc::agent_running() {
                    self.log.write("automation: cleared (tray agent gone)");
                    self.overlay = chroma_core::Override::default();
                    self.apply_effective();
                }
            }
            if let Some(keys) = inputs.keys(&self.inventory.devices, &self.user.0) {
                self.set_inputs(Some(keys), None);
                self.shared.notify();
            }
            self.check_board();
            self.reap();
            let mut due = self
                .retries
                .values()
                .map(|r| r.due)
                .chain(rescan_at)
                .chain(memory.due);
            if due.any(|at| at <= Instant::now()) {
                rescan_at = None;
                if !self.rescan() {
                    rescan_at = Some(Instant::now() + Duration::from_secs(2));
                }
                let pending = devices::memory_pending();
                if memory.scanned(pending, Instant::now())
                    && let Err(BusError::Transient(why)) = devices::memory_bus()
                {
                    self.warnings.retain(|w| !w.starts_with(MEMORY_OFF));
                    self.warn(memory_off(&why));
                }
                if self.opts.mode == IoMode::Hardware && devices::memory_bus().is_ok() {
                    self.warnings.retain(|w| !w.starts_with(MEMORY_OFF));
                }
            }

            // Screen capture lives in a helper process only while it is needed.
            let any_active = self
                .workers
                .values()
                .any(|w| w.report.lock().unwrap().status.state == DeviceState::Active);
            let scene = self.shared.scene.read().unwrap().clone();
            let screen = self.shared.program.read().unwrap().needs().screen;
            let wanted = (self.shared.enabled.load(Relaxed) && screen && any_active)
                .then_some(scene.display);
            supervisor.want(wanted);
            music.want(listening && any_active);
            // Any change wakes the workers: one may have come to rest at the end of the
            // last beat a moment before the music goes on.
            let levels = music.poll().unwrap_or_default();
            if levels != heard {
                heard = levels;
                self.set_inputs(None, Some(levels));
                self.shared.notify();
            }
            inputs.publish_needs(NeedsMsg {
                keys: enabled && needs.keys,
                audio: listening,
            });
            self.shared.set_grid(supervisor.poll().unwrap_or_default());

            if self.inventory_dirty {
                self.collect_inventory();
                if ipc::send_json(&mut inventory_ch, &self.inventory, &mut scratch).is_ok() {
                    self.inventory_dirty = false;
                }
            }

            if studio_checked.elapsed() >= Duration::from_millis(250) {
                studio_open = ipc::studio_open();
                studio_checked = Instant::now();
            }
            if (studio_open || status_wanted) && last_status.elapsed() >= Duration::from_millis(100)
            {
                status_wanted = false;
                if last_meter.elapsed() >= Duration::from_secs(1) {
                    meter.sample();
                    last_meter = Instant::now();
                }
                if displays_at.elapsed() >= Duration::from_secs(5) {
                    displays = capture::displays();
                    displays_at = Instant::now();
                }
                let mut status = self.status(&supervisor, &meter, &displays, screen);
                status.override_reason = if self.overlay.is_active() {
                    self.overlay.reason.clone()
                } else {
                    String::new()
                };
                status.needs = NeedsMsg {
                    keys: needs.keys,
                    audio: needs.audio,
                };
                status.audio = music.status();
                if ipc::send_json(&mut status_ch, &status, &mut scratch).is_err() {
                    self.log.write("status message exceeded its channel");
                }
                last_status = Instant::now();
            }
        }

        self.log.write("stop requested");
        music.shutdown();
        self.shutdown();
        0
    }

    /// Collects finished workers and schedules their reopen.
    fn reap(&mut self) {
        let finished: Vec<String> = self
            .workers
            .iter()
            .filter(|(_, w)| w.handle.is_finished())
            .map(|(k, _)| k.clone())
            .collect();
        for key in finished {
            let worker = self.workers.remove(&key).unwrap();
            let fault = worker
                .handle
                .join()
                .unwrap_or_else(|_| Some(Fault::Io("worker panicked".into())));
            let (mut status, info) = {
                let report = worker.report.lock().unwrap();
                (report.status.clone(), report.info.clone())
            };
            self.inventory_dirty = true;
            let Some(fault) = fault else { continue };
            status.state = fault_state(&fault);
            status.error = fault.to_string();
            status.hz = 0.0;
            let previous = worker
                .previous_backoff
                .filter(|_| worker.started.elapsed() < HEALTHY_RUN);
            let previous_info = worker.previous_info;
            let backoff = next_backoff(&fault, previous);
            // Once the backoff stopped growing, the same line again says nothing new.
            if previous != Some(backoff) || worker.previous_error != status.error {
                self.log
                    .write(&format!("{key}: {fault}; retry in {backoff:?}"));
            }
            self.retries.insert(
                key,
                Retry {
                    due: Instant::now() + backoff,
                    backoff,
                    status,
                    info: info.or(previous_info),
                },
            );
        }
    }

    /// Returns false when enumeration failed; the caller schedules another attempt.
    fn rescan(&mut self) -> bool {
        let options = devices::ScanOptions {
            experimental: self.experimental,
        };
        let candidates = match devices::scan(self.opts.mode, options) {
            Ok(candidates) => candidates,
            Err(error) => {
                self.warn(format!("Device scan failed: {error}"));
                // Try again later rather than on every pass.
                let later = Instant::now() + Duration::from_secs(2);
                for retry in self.retries.values_mut() {
                    retry.due = retry.due.max(later);
                }
                return false;
            }
        };
        let present: Vec<String> = candidates.iter().map(|c| c.key.clone()).collect();
        // Experimental switched off: stop and release those devices (ADR-024).
        if !self.experimental {
            for worker in self.workers.values() {
                if worker
                    .report
                    .lock()
                    .unwrap()
                    .info
                    .as_ref()
                    .is_some_and(|i| i.experimental)
                {
                    worker.stop.store(true, Relaxed);
                }
            }
            self.shared.notify();
        }
        let before = self.retries.len();
        self.retries.retain(|key, _| present.contains(key));
        self.names
            .retain(|key, _| present.contains(key) || self.workers.contains_key(key));
        if self.retries.len() != before {
            self.inventory_dirty = true;
        }
        for candidate in candidates {
            let key = candidate.key.clone();
            self.names.insert(key.clone(), candidate.name.clone());
            if self.workers.contains_key(&key) {
                continue;
            }
            if self
                .retries
                .get(&key)
                .is_some_and(|r| r.due > Instant::now())
            {
                continue;
            }
            self.spawn(candidate);
        }
        true
    }

    fn spawn(&mut self, candidate: Candidate) {
        let key = candidate.key.clone();
        let status = DeviceStatus {
            key: key.clone(),
            name: candidate.name.clone(),
            ..Default::default()
        };
        let report = Arc::new(Mutex::new(Report {
            status,
            info: None,
            info_seq: 0,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (shared, mode) = (self.shared.clone(), self.opts.mode);
        let (worker_report, worker_stop) = (report.clone(), stop.clone());
        // The device leaves the retry list while its worker runs; a later fault puts it
        // back with the carried-over backoff.
        let retry = self.retries.remove(&key);
        let spawned = thread::Builder::new()
            .name(format!("device {key}"))
            .stack_size(256 * 1024)
            .spawn(move || run_worker(candidate, mode, shared, worker_stop, worker_report));
        match spawned {
            Ok(handle) => {
                self.workers.insert(
                    key,
                    Worker {
                        stop,
                        report,
                        handle,
                        started: Instant::now(),
                        previous_backoff: retry.as_ref().map(|r| r.backoff),
                        previous_error: retry
                            .as_ref()
                            .map(|r| r.status.error.clone())
                            .unwrap_or_default(),
                        previous_info: retry.and_then(|r| r.info),
                    },
                );
                self.inventory_dirty = true;
            }
            Err(error) => {
                self.warn(format!("Cannot start a worker for {key}: {error}"));
                if let Some(mut retry) = retry {
                    retry.backoff = (retry.backoff * 2).min(Duration::from_secs(30));
                    retry.due = Instant::now() + retry.backoff;
                    self.retries.insert(key, retry);
                }
            }
        }
    }

    fn collect_inventory(&mut self) {
        let mut devices: Vec<DeviceInfo> = self
            .workers
            .values()
            // A restarting worker has no layout until its probe finishes; keep showing
            // the last one so the device does not blink off the canvas.
            .filter_map(|w| {
                w.report
                    .lock()
                    .unwrap()
                    .info
                    .clone()
                    .or_else(|| w.previous_info.clone())
            })
            .chain(self.retries.values().filter_map(|r| r.info.clone()))
            .collect();
        devices.sort_by(|a, b| a.key.cmp(&b.key));
        if devices != self.inventory.devices {
            self.inventory.devices = devices;
            self.inventory.revision = chroma_core::now_ms().max(self.inventory.revision + 1);
        }
    }

    fn status(
        &mut self,
        supervisor: &capture::Supervisor,
        meter: &sys::Meter,
        displays: &[String],
        screen: bool,
    ) -> Status {
        let mut devices: Vec<DeviceStatus> = Vec::new();
        let mut info_changed = false;
        for worker in self.workers.values() {
            let report = worker.report.lock().unwrap();
            devices.push(report.status.clone());
            let shown = self
                .inventory
                .devices
                .iter()
                .any(|d| Some(d) == report.info.as_ref());
            info_changed |= report.info.is_some() && !shown;
        }
        devices.extend(self.retries.values().map(|r| r.status.clone()));
        devices.sort_by(|a, b| a.key.cmp(&b.key));
        if info_changed {
            self.inventory_dirty = true;
        }
        Status {
            override_reason: String::new(),
            needs: Default::default(),
            audio: Default::default(),
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
            timestamp_ms: chroma_core::now_ms(),
            revision: self.control_revision,
            inventory_revision: self.inventory.revision,
            enabled: self.shared.enabled.load(Relaxed),
            devices,
            capture: supervisor.status(),
            displays: displays.to_vec(),
            warnings: self.warnings.clone(),
            grid: if screen {
                self.shared.picture.read().unwrap().grid.clone()
            } else {
                Vec::new()
            },
            cpu: meter.cpu,
            ram_mb: meter.ram_mb,
            uptime_secs: self.shared.start.elapsed().as_secs(),
        }
    }

    fn shutdown(&mut self) {
        self.shared.stop.store(true, Relaxed);
        for worker in self.workers.values() {
            worker.stop.store(true, Relaxed);
        }
        self.shared.notify();
        // Give workers a moment to hand devices back; never block on a stuck driver call.
        let deadline = Instant::now() + Duration::from_millis(600);
        while Instant::now() < deadline && self.workers.values().any(|w| !w.handle.is_finished()) {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

/// `--probe`: lists matched devices and runs each read-only probe.
pub fn probe(mode: IoMode) -> i32 {
    if mode == IoMode::Hardware {
        match devices::asus_atk::read_board_lighting() {
            Ok(v) => println!(
                "motherboard RGB LED switch: {}",
                if v == 1 { "on" } else { "off" }
            ),
            Err(why) => println!("motherboard RGB LED switch: {why}"),
        }
        match devices::memory_bus() {
            Ok(bus) => println!("memory lighting bus: {bus}"),
            Err(BusError::Unavailable(why) | BusError::Transient(why)) => {
                println!("{}", memory_off(&why))
            }
            Err(BusError::Absent) => {}
        }
    }
    // Experimental rows are probed only when the user turned them on (ADR-024).
    let experimental = chroma_core::storage::load().is_ok_and(|c| c.experimental_devices);
    match devices::scan(mode, devices::ScanOptions { experimental }) {
        Err(error) => {
            println!("scan failed: {error}");
            1
        }
        Ok(candidates) => {
            println!("{} lighting device(s) found", candidates.len());
            for candidate in candidates {
                match candidate.open(mode) {
                    Ok(device) => {
                        let info: DeviceInfo = device.info();
                        println!(
                            "  {} ({}): {} LEDs, {}",
                            info.name,
                            info.key,
                            info.led_count(),
                            info.detail
                        );
                        for part in &info.parts {
                            println!(
                                "      part {} \"{}\": {} LEDs",
                                part.key,
                                part.name,
                                part.points.len()
                            );
                        }
                    }
                    Err(fault) => println!("  {} ({}): {fault}", candidate.name, candidate.key),
                }
            }
            for (index, display) in capture::displays().iter().enumerate() {
                println!("display {index}: {display}");
            }
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_grows_and_caps_per_fault() {
        let busy = Fault::Busy;
        let mut b = next_backoff(&busy, None);
        assert_eq!(b, Duration::from_secs(2));
        for _ in 0..10 {
            b = next_backoff(&busy, Some(b));
        }
        assert_eq!(b, Duration::from_secs(30));
        let io = Fault::Io("x".into());
        assert_eq!(next_backoff(&io, None), Duration::from_millis(250));
        assert_eq!(
            next_backoff(&io, Some(Duration::from_secs(60))),
            Duration::from_secs(8)
        );
        let rejected = Fault::Rejected("no reply".into());
        assert_eq!(next_backoff(&rejected, None), Duration::from_secs(30));
        assert_eq!(
            next_backoff(&rejected, Some(Duration::from_secs(400))),
            Duration::from_secs(600)
        );
    }

    #[test]
    fn memory_is_looked_for_on_its_own_schedule() {
        let mut m = MemoryRetry::default();
        let t0 = Instant::now();
        assert!(!m.scanned(true, t0));
        assert_eq!(m.due, Some(t0 + Duration::from_secs(5)));
        // Scans for another device in between change nothing.
        for ms in [250, 750, 1750] {
            assert!(!m.scanned(true, t0 + Duration::from_millis(ms)));
        }
        assert_eq!((m.tries, m.due), (0, Some(t0 + Duration::from_secs(5))));
        let (mut told, mut waits) = (0, Vec::new());
        while let Some(due) = m.due {
            told += u32::from(m.scanned(true, due));
            waits.extend(m.due.map(|next| (next - due).as_secs()));
        }
        assert_eq!(told, 1);
        assert_eq!(waits.len() as u32, MemoryRetry::TRIES - 1);
        assert_eq!(waits[..5], [10, 20, 40, 60, 60]);
        assert!(!m.scanned(true, t0) && m.due.is_none(), "given up");
        // An answer, or a fresh start after a device change, begins again.
        assert!(!m.scanned(false, t0));
        assert_eq!(m.tries, 0);
    }

    #[test]
    fn patience_covers_a_busy_bus_and_a_few_lost_transfers() {
        let t0 = Instant::now();
        let mut p = Patience::default();
        for s in 0..10 {
            assert!(p.allows(&Fault::Busy, t0 + Duration::from_secs(s)), "{s} s");
        }
        assert!(!p.allows(&Fault::Busy, t0 + Patience::BUSY));
        p.worked();
        assert!(p.allows(&Fault::Busy, t0 + Patience::BUSY), "starts over");
        p.worked();
        for _ in 0..Patience::FAULTS {
            assert!(p.allows(&Fault::Timeout, t0));
        }
        assert!(!p.allows(&Fault::Timeout, t0));
    }

    #[test]
    fn faults_map_to_visible_states() {
        assert_eq!(fault_state(&Fault::Busy), DeviceState::Busy);
        assert_eq!(fault_state(&Fault::Gone), DeviceState::Gone);
        assert_eq!(
            fault_state(&Fault::Rejected("x".into())),
            DeviceState::Rejected
        );
        assert_eq!(fault_state(&Fault::Timeout), DeviceState::Error);
    }
}

/// The whole way from captured pictures to a slow device, in real time.
#[cfg(test)]
mod screen_tests {
    use super::*;
    use chroma_core::{GRID_CELLS, Kind, PartInfo};

    type Written = Arc<Mutex<Vec<(Instant, Rgb)>>>;

    /// Speakers that take a frame every 64 ms and keep what they were sent.
    struct Speakers(Written);

    impl devices::Device for Speakers {
        fn info(&self) -> DeviceInfo {
            DeviceInfo {
                key: "speakers".into(),
                kind: Kind::Speaker,
                parts: vec![PartInfo {
                    key: "left".into(),
                    spread: [0.15, 0.19],
                    points: vec![[0.5, 0.5]],
                    ..Default::default()
                }],
                ..Default::default()
            }
        }
        fn configure(&mut self, _: &DeviceSettings) -> bool {
            false
        }
        fn init(&mut self) -> Result<(), Fault> {
            Ok(())
        }
        fn write(&mut self, frame: &[Rgb]) -> Result<(), Fault> {
            self.0.lock().unwrap().push((Instant::now(), frame[0]));
            Ok(())
        }
        fn min_interval(&self) -> Duration {
            Duration::from_millis(64)
        }
    }

    /// Shows `pictures` grey levels, `every` apart, then keeps the last one for a while.
    /// Returns when each picture came and what the speakers were sent.
    fn play(guard: bool, every: Duration, pictures: &[u8]) -> (Vec<Instant>, Vec<(Instant, u8)>) {
        let scene = Scene {
            effect: Effect::Screen,
            brightness: 1.0,
            smoothing_ms: 11,
            flicker_guard: guard,
            ..Scene::default()
        };
        let shared = Arc::new(Shared::new(scene, true, false));
        let stop = Arc::new(AtomicBool::new(false));
        let written = Written::default();
        let worker = {
            let (shared, stop) = (shared.clone(), stop.clone());
            let device = Box::new(Speakers(written.clone()));
            let report = Mutex::new(Report {
                status: DeviceStatus::default(),
                info: None,
                info_seq: 0,
            });
            thread::spawn(move || drive("speakers", device, &shared, &stop, &report).is_none())
        };
        let mut shown = Vec::new();
        for &level in pictures {
            shared.set_grid(&[[level; 3]; GRID_CELLS]);
            shown.push(Instant::now());
            thread::sleep(every);
        }
        // Until the lights are there, longer on a busy PC.
        let last = pictures.last().copied();
        for _ in 0..80 {
            thread::sleep(Duration::from_millis(100));
            if written.lock().unwrap().last().map(|w| w.1[0]) == last {
                break;
            }
        }
        thread::sleep(Duration::from_millis(1200));
        stop.store(true, Relaxed);
        shared.notify();
        assert!(worker.join().unwrap());
        let written = written.lock().unwrap();
        (shown, written.iter().map(|(at, c)| (*at, c[0])).collect())
    }

    #[test]
    fn slow_speakers_do_not_flicker_with_a_low_fps_window() {
        let pictures: Vec<u8> = (0..20).map(|n| [60, 180][n % 2]).chain([200]).collect();
        let every = Duration::from_millis(100);
        let run = |guard| {
            thread::spawn({
                let pictures = pictures.clone();
                move || play(guard, every, &pictures)
            })
        };
        let (on, off) = (run(true), run(false));
        let jump = |(shown, written): &(Vec<Instant>, Vec<(Instant, u8)>)| {
            // From the first half second (detection) to the last flip.
            let during = |at: &Instant| (shown[5]..shown[20]).contains(at);
            let levels: Vec<u8> = written
                .iter()
                .filter(|(at, _)| during(at))
                .map(|w| w.1)
                .collect();
            assert!(levels.len() >= 3, "{levels:?}");
            levels.windows(2).map(|w| w[0].abs_diff(w[1])).max()
        };
        let (on, off) = (on.join().unwrap(), off.join().unwrap());
        assert!(jump(&off) >= Some(80), "without the guard: {off:?}");
        assert!(jump(&on) <= Some(24), "with the guard: {on:?}");
        for (_, written) in [&on, &off] {
            assert_eq!(written.last().unwrap().1, 200, "arrives in the end");
        }
    }

    #[test]
    fn a_single_change_after_a_still_picture_is_quick() {
        let (shown, written) = play(true, Duration::from_millis(1200), &[40, 200]);
        let there = written.iter().find(|w| w.1 >= 195).unwrap().0;
        let took = there - shown[1];
        // The fade of a cut takes about 0.3 s; the rest is room for a busy machine.
        assert!(took < Duration::from_millis(600), "{took:?}: {written:?}");
        // At rest only the keep-alive writes.
        let still = written.iter().filter(|w| w.0 > there).count();
        assert!(still <= 3, "{written:?}");
    }
}

#[cfg(test)]
mod saver_tests {
    use super::*;
    use chroma_core::Kind;

    #[test]
    fn power_saver_lowers_rates_and_never_raises_them() {
        let own = Duration::from_millis(10);
        assert_eq!(frame_interval(own, Kind::Keyboard, false), FRAME);
        assert_eq!(
            frame_interval(own, Kind::Keyboard, true),
            Duration::from_millis(33)
        );
        assert_eq!(
            frame_interval(own, Kind::Memory, true),
            Duration::from_millis(66)
        );
        let slow = Duration::from_millis(100);
        assert_eq!(frame_interval(slow, Kind::Memory, true), slow);
        assert_eq!(
            frame_interval(Duration::from_millis(40), Kind::Memory, false),
            Duration::from_millis(40)
        );
    }
}
