//! Engine-side helper supervision. No D3D, DXGI or audio APIs here; every call returns in a
//! few ms.
//!
//! The timing logic lives in [`Watch`], which takes the current time as an argument and
//! talks to the helper through the [`Launcher`]/[`Child`]/[`Feed`] seams, so respawn,
//! backoff and linger are unit-tested without processes or real time. What a helper
//! publishes is described by a [`Wire`]: [`Grid`] for the screen-capture helper (ADR-003)
//! and `audio::Music` for the music helper (ADR-020), so both run the same state machine.

use super::{Header, copy_cells, parse};
use chroma_core::{
    CaptureStatus, GRID_CELLS, Rgb,
    bus::Channel,
    ipc::{self, CaptureState},
};
use std::{
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::PathBuf,
    process::{Command, Stdio},
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::{CloseHandle, HANDLE},
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        },
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
        Threading::CREATE_NO_WINDOW,
    },
};
use windows::core::PCWSTR;

/// The helper is restarted when nothing arrived on its channel for this long.
pub const STALE_HEARTBEAT: Duration = Duration::from_secs(3);
/// Data older than this is not returned (callers render dark or silent).
pub const FRESH_GRID: Duration = Duration::from_secs(1);
/// How long an unwanted helper is kept before it is stopped.
pub const LINGER: Duration = Duration::from_secs(5);
pub const RESPAWN_MIN: Duration = Duration::from_secs(1);
pub const RESPAWN_MAX: Duration = Duration::from_secs(30);
/// Healthy running time after which the respawn backoff starts from 1 s again.
pub const HEALTHY_RESET: Duration = Duration::from_secs(30);
/// Longest wait for a killed helper to finish exiting before a new one is started (the
/// new one would otherwise find its role still held and exit).
const REAP_WAIT: Duration = Duration::from_secs(2);
/// fps and helper RAM sampling period.
const SAMPLE: Duration = Duration::from_secs(1);

/// A running helper process.
pub trait Child {
    /// Exit code once the process has exited. Never blocks.
    fn exited(&mut self) -> Option<i32>;
    /// Requests termination. Never blocks.
    fn kill(&mut self);
    /// Working set in bytes.
    fn working_set(&self) -> Option<u64>;
}

/// Starts helpers. `target` is what the helper works on: the display index for capture,
/// always 0 for the music helper.
pub trait Launcher {
    type Child: Child;
    fn spawn(&mut self, target: usize) -> Result<Self::Child, String>;
}

/// The helper's channel: returns the encoded frame if it changed since the last call.
pub trait Feed {
    fn read_new(&mut self) -> Option<&[u8]>;
}

/// What a helper publishes, as far as supervision needs to know.
pub trait Wire {
    /// Helper name used in errors ("The capture helper exited ...").
    const NAME: &'static str;
    /// Decoded frame header, kept between polls.
    type Header: Copy;
    /// What [`Watch::poll`] hands out while data is fresh.
    type Output: ?Sized;

    /// Decodes `bytes`. `None` when malformed or written for another target (a helper
    /// being replaced). Keeps the payload of running frames for [`Wire::output`].
    fn read(&mut self, bytes: &[u8], target: usize) -> Option<Self::Header>;
    /// Whether the frame carries live data.
    fn running(header: &Self::Header) -> bool;
    /// Count of new data frames since the helper started (fps); 0 when not counted.
    fn frame(header: &Self::Header) -> u64;
    /// Recoveries the helper made by itself.
    fn resets(header: &Self::Header) -> u64;
    /// State label for status: Starting, Running, Recovering or Unavailable.
    fn label(header: &Self::Header) -> &'static str;
    /// Error to show while not running, if the frame names one.
    fn fault(header: &Self::Header) -> Option<&'static str>;
    /// The latest running payload.
    fn output(&self) -> &Self::Output;
}

/// The capture helper's grid channel ([`chroma_core::ipc::GridFrame`] plus fault code).
pub struct Grid {
    cells: Vec<Rgb>,
}

impl Default for Grid {
    fn default() -> Self {
        Self {
            cells: vec![[0; 3]; GRID_CELLS],
        }
    }
}

impl Wire for Grid {
    const NAME: &'static str = "capture";
    type Header = Header;
    type Output = [Rgb];

    fn read(&mut self, bytes: &[u8], target: usize) -> Option<Header> {
        let (header, raw) = parse(bytes)?;
        // Frames written for another display come from a helper being replaced.
        if header.display as usize != target {
            return None;
        }
        if header.state == CaptureState::Running {
            copy_cells(raw, &mut self.cells);
        }
        Some(header)
    }

    fn running(header: &Header) -> bool {
        header.state == CaptureState::Running
    }

    fn frame(header: &Header) -> u64 {
        header.frame
    }

    fn resets(header: &Header) -> u64 {
        u64::from(header.resets)
    }

    fn label(header: &Header) -> &'static str {
        header.state.label()
    }

    fn fault(header: &Header) -> Option<&'static str> {
        header.fault.map(|fault| fault.message())
    }

    fn output(&self) -> &[Rgb] {
        &self.cells
    }
}

struct Helper<C, H> {
    child: C,
    target: usize,
    spawned_at: Instant,
    last_beat: Option<Instant>,
    healthy_since: Option<Instant>,
    header: Option<H>,
}

/// Supervisor state machine with an injected clock.
pub struct Watch<L: Launcher, F: Feed, W: Wire = Grid> {
    launcher: L,
    feed: F,
    wire: W,
    wanted: Option<usize>,
    linger_until: Option<Instant>,
    helper: Option<Helper<L::Child, W::Header>>,
    dying: Option<(L::Child, Instant)>,
    respawn_at: Option<Instant>,
    backoff: Duration,
    data_at: Option<Instant>,
    window_start: Instant,
    window_frames: u64,
    fps: f32,
    ram_mb: f32,
    next_sample: Instant,
    /// Helper resets of retired helpers plus supervisor respawns.
    resets_base: u64,
    state: &'static str,
    error: String,
    target: usize,
}

impl<L: Launcher, F: Feed> Watch<L, F, Grid> {
    /// A watch over the capture helper.
    pub fn new(launcher: L, feed: F, now: Instant) -> Self {
        Self::with_wire(launcher, feed, Grid::default(), now)
    }

    pub fn status(&self) -> CaptureStatus {
        CaptureStatus {
            state: self.state.to_string(),
            fps: self.fps(),
            resets: self.resets(),
            display: self.target,
            error: self.error.clone(),
            helper_ram_mb: self.helper_ram_mb(),
        }
    }
}

impl<L: Launcher, F: Feed, W: Wire> Watch<L, F, W> {
    /// A watch over a helper that publishes `wire` frames.
    pub fn with_wire(launcher: L, feed: F, wire: W, now: Instant) -> Self {
        Self {
            launcher,
            feed,
            wire,
            wanted: None,
            linger_until: None,
            helper: None,
            dying: None,
            respawn_at: None,
            backoff: RESPAWN_MIN,
            data_at: None,
            window_start: now,
            window_frames: 0,
            fps: 0.0,
            ram_mb: 0.0,
            next_sample: now + SAMPLE,
            resets_base: 0,
            state: "Off",
            error: String::with_capacity(256),
            target: 0,
        }
    }

    /// `Some(target)`: keep a helper for `target` running. `None`: stop it after [`LINGER`].
    pub fn want(&mut self, target: Option<usize>, now: Instant) {
        self.receive(now);
        match target {
            Some(target) => {
                self.linger_until = None;
                if self.helper.as_ref().is_some_and(|h| h.target != target)
                    || (self.helper.is_none() && self.wanted != Some(target))
                {
                    // A target change is not a failure: restart without penalty.
                    self.stop(now);
                    self.backoff = RESPAWN_MIN;
                }
                self.wanted = Some(target);
                self.target = target;
            }
            None => {
                if self.wanted.take().is_some() {
                    self.linger_until = Some(now + LINGER);
                }
            }
        }
        self.drive(now);
        self.update_state();
    }

    /// Takes in the newest message. Always before [`Self::drive`] judges the heartbeat:
    /// a caller that was held up elsewhere must not blame a helper that kept beating.
    fn receive(&mut self, now: Instant) {
        if let Some(helper) = self.helper.as_mut()
            && let Some(bytes) = self.feed.read_new()
            && let Some(header) = self.wire.read(bytes, helper.target)
        {
            helper.last_beat = Some(now);
            if W::running(&header) {
                self.data_at = Some(now);
                helper.healthy_since.get_or_insert(now);
            } else {
                helper.healthy_since = None;
            }
            let previous = helper.header.as_ref().map_or(0, W::frame);
            self.window_frames += W::frame(&header).saturating_sub(previous);
            helper.header = Some(header);
        }
    }

    /// The latest running payload if it is newer than [`FRESH_GRID`].
    pub fn poll(&mut self, now: Instant) -> Option<&W::Output> {
        self.receive(now);
        self.drive(now);
        if now >= self.next_sample {
            let elapsed = now.duration_since(self.window_start).as_secs_f32();
            self.fps = if elapsed > 0.0 {
                self.window_frames as f32 / elapsed
            } else {
                0.0
            };
            self.window_start = now;
            self.window_frames = 0;
            self.ram_mb = self
                .helper
                .as_ref()
                .and_then(|helper| helper.child.working_set())
                .map_or(0.0, |bytes| bytes as f32 / (1024.0 * 1024.0));
            self.next_sample = now + SAMPLE;
        }
        self.update_state();
        let fresh = self.helper.is_some()
            && self
                .data_at
                .is_some_and(|at| now.duration_since(at) < FRESH_GRID);
        fresh.then_some(self.wire.output())
    }

    /// Off, Starting, Running, Recovering or Unavailable.
    pub fn state(&self) -> &'static str {
        self.state
    }

    /// Why the helper is not running; empty while it is.
    pub fn error(&self) -> &str {
        &self.error
    }

    /// New data frames per second over the last sample period; 0 while off.
    pub fn fps(&self) -> f32 {
        if self.state == "Off" { 0.0 } else { self.fps }
    }

    /// Supervisor respawns plus the recoveries every helper made by itself.
    pub fn resets(&self) -> u64 {
        let helper_resets = self
            .helper
            .as_ref()
            .and_then(|helper| helper.header.as_ref())
            .map_or(0, W::resets);
        self.resets_base + helper_resets
    }

    /// Working set of the current helper; 0 when none runs.
    pub fn helper_ram_mb(&self) -> f32 {
        if self.helper.is_some() {
            self.ram_mb
        } else {
            0.0
        }
    }

    /// Kills every helper this watch started.
    pub fn shutdown(&mut self) {
        if let Some(mut helper) = self.helper.take() {
            helper.child.kill();
        }
        if let Some((mut child, _)) = self.dying.take() {
            child.kill();
        }
    }

    fn child(&self) -> Option<&L::Child> {
        self.helper.as_ref().map(|helper| &helper.child)
    }

    fn drive(&mut self, now: Instant) {
        if self.wanted.is_none() && self.linger_until.is_some_and(|until| now >= until) {
            self.linger_until = None;
            self.stop(now);
        }
        if let Some((child, since)) = self.dying.as_mut()
            && (child.exited().is_some() || now.duration_since(*since) >= REAP_WAIT)
        {
            self.dying = None;
        }
        if let Some(helper) = self.helper.as_mut() {
            if let Some(code) = helper.child.exited() {
                self.fail(
                    now,
                    &format!("The {} helper exited (code {code}); restarting it", W::NAME),
                );
            } else if now.duration_since(helper.last_beat.unwrap_or(helper.spawned_at))
                > STALE_HEARTBEAT
            {
                self.fail(
                    now,
                    &format!("The {} helper stopped responding; restarting it", W::NAME),
                );
            } else if helper
                .healthy_since
                .is_some_and(|since| now.duration_since(since) >= HEALTHY_RESET)
            {
                self.backoff = RESPAWN_MIN;
            }
        }
        if self.helper.is_none()
            && self.dying.is_none()
            && let Some(target) = self.wanted
            && self.respawn_at.is_none_or(|at| now >= at)
        {
            self.spawn(target, now);
        }
    }

    fn spawn(&mut self, target: usize, now: Instant) {
        // Whatever is in the channel was written by an earlier helper.
        let _ = self.feed.read_new();
        match self.launcher.spawn(target) {
            Ok(child) => {
                self.respawn_at = None;
                self.helper = Some(Helper {
                    child,
                    target,
                    spawned_at: now,
                    last_beat: None,
                    healthy_since: None,
                    header: None,
                });
            }
            Err(message) => self.schedule_respawn(now, &message),
        }
    }

    fn fail(&mut self, now: Instant, reason: &str) {
        self.retire(now);
        self.resets_base += 1;
        self.schedule_respawn(now, reason);
    }

    fn schedule_respawn(&mut self, now: Instant, reason: &str) {
        self.respawn_at = Some(now + self.backoff);
        self.backoff = (self.backoff * 2).min(RESPAWN_MAX);
        set(&mut self.error, reason);
    }

    /// Replaces the helper (resume or user "recover"). The new one starts once the old
    /// one has exited, so it never finds its role still held.
    pub fn restart(&mut self, now: Instant) {
        self.stop(now);
    }

    /// Stops the helper without counting a failure.
    fn stop(&mut self, now: Instant) {
        self.retire(now);
        self.respawn_at = None;
    }

    /// Kills the current helper and keeps its handle until it has exited.
    fn retire(&mut self, now: Instant) {
        if let Some(mut helper) = self.helper.take() {
            helper.child.kill();
            self.resets_base += helper.header.as_ref().map_or(0, W::resets);
            if let Some((mut older, _)) = self.dying.replace((helper.child, now)) {
                older.kill();
            }
        }
        self.data_at = None;
    }

    fn update_state(&mut self) {
        self.state = match &self.helper {
            None if self.wanted.is_none() => {
                self.error.clear();
                "Off"
            }
            None if self.respawn_at.is_some() => "Recovering",
            None => "Starting",
            Some(Helper { header: None, .. }) => "Starting",
            Some(Helper {
                header: Some(header),
                ..
            }) => {
                if W::running(header) {
                    self.error.clear();
                } else if let Some(fault) = W::fault(header) {
                    set(&mut self.error, fault);
                }
                W::label(header)
            }
        };
    }
}

/// Replaces `target` without allocating when it already holds `value` or has room.
fn set(target: &mut String, value: &str) {
    if target != value {
        target.clear();
        target.push_str(value);
    }
}

/// Path of the running engine binary; helpers are started from it.
pub fn current_program() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from("openchroma-engine.exe"))
}

/// Keeps a screen-capture helper process alive for the engine (ADR-003).
#[allow(dead_code)] // Consumed by the engine runtime, which another package writes.
pub struct Supervisor {
    watch: Watch<ProcessLauncher, ChannelFeed>,
}

#[allow(dead_code)] // Consumed by the engine runtime, which another package writes.
impl Supervisor {
    pub fn new() -> Self {
        Self::with_program(current_program())
    }

    /// Supervises helpers started from `program` (tests point this at the built binary).
    pub(crate) fn with_program(program: PathBuf) -> Self {
        Self {
            watch: Watch::new(
                ProcessLauncher::new(program, "capture", "--capture", true),
                ChannelFeed::new(ipc::GRID),
                Instant::now(),
            ),
        }
    }

    /// `Some(n)`: keep a helper for display `n` running. `None`: not needed; the helper
    /// is stopped 5 s later.
    pub fn want(&mut self, display: Option<usize>) {
        self.watch.want(display, Instant::now());
    }

    /// `GRID_CELLS` cells if a frame newer than 1 s exists, else `None` (render dark).
    pub fn poll(&mut self) -> Option<&[Rgb]> {
        self.watch.poll(Instant::now())
    }

    /// Kills the helper and starts a fresh one once it has exited.
    pub fn restart(&mut self) {
        self.watch.restart(Instant::now());
    }

    pub fn status(&self) -> CaptureStatus {
        self.watch.status()
    }

    /// Process id of the current helper.
    pub(crate) fn helper_pid(&self) -> Option<u32> {
        self.watch.child().map(|child| child.child.id())
    }

    /// CPU time used by the current helper (live measurement only).
    #[cfg(test)]
    pub(crate) fn helper_cpu(&self) -> Option<Duration> {
        self.watch.child().and_then(ProcessChild::cpu_time)
    }

    /// CPU cycles used by the current helper (live measurement only).
    #[cfg(test)]
    pub(crate) fn helper_cycles(&self) -> Option<u64> {
        self.watch.child().and_then(ProcessChild::cycles)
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

/// Starts `program <switch> [target]` without a window inside a kill-on-close job.
pub struct ProcessLauncher {
    program: PathBuf,
    /// Helper name for errors, e.g. "capture".
    name: &'static str,
    /// Command-line switch that selects the helper, e.g. `--capture`.
    switch: &'static str,
    /// Whether the target index follows the switch (the capture display).
    pass_target: bool,
    job: Option<Job>,
}

impl ProcessLauncher {
    pub fn new(
        program: PathBuf,
        name: &'static str,
        switch: &'static str,
        pass_target: bool,
    ) -> Self {
        Self {
            program,
            name,
            switch,
            pass_target,
            job: None,
        }
    }
}

impl Launcher for ProcessLauncher {
    type Child = ProcessChild;

    fn spawn(&mut self, target: usize) -> Result<ProcessChild, String> {
        if self.job.is_none() {
            // Without the job the helper still exits within a few seconds of the engine.
            self.job = Job::new().ok();
        }
        let mut command = Command::new(&self.program);
        command.arg(self.switch);
        if self.pass_target {
            command.arg(target.to_string());
        }
        let child = command
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| format!("Could not start the {} helper: {error}", self.name))?;
        if let Some(job) = &self.job {
            let _ = unsafe { AssignProcessToJobObject(job.0, HANDLE(child.as_raw_handle())) };
        }
        Ok(ProcessChild { child })
    }
}

pub struct ProcessChild {
    child: std::process::Child,
}

impl ProcessChild {
    /// Kernel + user CPU time so far (live measurement only).
    #[cfg(test)]
    pub(crate) fn cpu_time(&self) -> Option<Duration> {
        use windows::Win32::{Foundation::FILETIME, System::Threading::GetProcessTimes};
        let [mut created, mut exited, mut kernel, mut user] = [FILETIME::default(); 4];
        unsafe {
            GetProcessTimes(
                HANDLE(self.child.as_raw_handle()),
                &mut created,
                &mut exited,
                &mut kernel,
                &mut user,
            )
        }
        .ok()?;
        let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
        Some(Duration::from_nanos((ticks(kernel) + ticks(user)) * 100))
    }
}

#[cfg(test)]
impl ProcessChild {
    /// Cycle-accurate CPU use. Kernel/user times are charged per 15.6 ms clock tick and
    /// miss work this short; this counter does not.
    pub(crate) fn cycles(&self) -> Option<u64> {
        // Declared here to avoid a crate feature for a test-only measurement.
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn QueryProcessCycleTime(process: *mut core::ffi::c_void, cycles: *mut u64) -> i32;
        }
        let mut cycles = 0;
        let ok = unsafe { QueryProcessCycleTime(self.child.as_raw_handle(), &mut cycles) };
        (ok != 0).then_some(cycles)
    }
}

impl Child for ProcessChild {
    fn exited(&mut self) -> Option<i32> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(status.code().unwrap_or(-1)),
            Ok(None) => None,
            Err(_) => Some(-1),
        }
    }

    fn kill(&mut self) {
        // TerminateProcess; returns immediately. An already exited child is fine.
        let _ = self.child.kill();
    }

    fn working_set(&self) -> Option<u64> {
        let mut counters = PROCESS_MEMORY_COUNTERS {
            cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        unsafe {
            GetProcessMemoryInfo(
                HANDLE(self.child.as_raw_handle()),
                &mut counters,
                counters.cb,
            )
        }
        .ok()?;
        Some(counters.WorkingSetSize as u64)
    }
}

/// Job object that terminates every assigned process when its last handle closes, so a
/// helper cannot outlive the engine even if the engine crashes.
struct Job(HANDLE);

// A kernel handle may be used and closed from any thread.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    fn new() -> windows::core::Result<Self> {
        let job = Job(unsafe { CreateJobObjectW(None, PCWSTR::null())? });
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                size_of_val(&info) as u32,
            )?;
        }
        Ok(job)
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The shared-memory grid channel, opened lazily so a transient failure is retried.
pub struct ChannelFeed {
    name: &'static str,
    capacity: usize,
    channel: Option<Channel>,
    bytes: Vec<u8>,
}

impl ChannelFeed {
    pub fn new((name, capacity): (&'static str, usize)) -> Self {
        Self {
            name,
            capacity,
            channel: Channel::open(name, capacity).ok(),
            bytes: Vec::with_capacity(capacity),
        }
    }
}

impl Feed for ChannelFeed {
    fn read_new(&mut self) -> Option<&[u8]> {
        if self.channel.is_none() {
            self.channel = Channel::open(self.name, self.capacity).ok();
        }
        self.channel.as_mut()?.read_new(&mut self.bytes)?;
        Some(&self.bytes)
    }
}

/// Process and channel fakes shared by the capture and audio supervisor tests.
#[cfg(test)]
pub(crate) mod fake {
    use super::{Child, Feed, Launcher};
    use std::{cell::RefCell, collections::VecDeque, rc::Rc};

    #[derive(Default)]
    pub(crate) struct Procs {
        pub(crate) spawned: Vec<usize>,
        pub(crate) alive: Vec<bool>,
        pub(crate) killed: Vec<bool>,
        pub(crate) fail_spawns: u32,
        /// Killed processes linger as not-yet-exited (stuck in a driver call).
        pub(crate) zombie_on_kill: bool,
    }

    pub(crate) struct FakeChild {
        id: usize,
        procs: Rc<RefCell<Procs>>,
    }

    impl Child for FakeChild {
        fn exited(&mut self) -> Option<i32> {
            let procs = self.procs.borrow();
            (!procs.alive[self.id]).then_some(1)
        }
        fn kill(&mut self) {
            let mut procs = self.procs.borrow_mut();
            procs.killed[self.id] = true;
            if !procs.zombie_on_kill {
                procs.alive[self.id] = false;
            }
        }
        fn working_set(&self) -> Option<u64> {
            Some(40 * 1024 * 1024)
        }
    }

    pub(crate) struct FakeLauncher(pub(crate) Rc<RefCell<Procs>>);

    impl Launcher for FakeLauncher {
        type Child = FakeChild;
        fn spawn(&mut self, display: usize) -> Result<FakeChild, String> {
            let mut procs = self.0.borrow_mut();
            if procs.fail_spawns > 0 {
                procs.fail_spawns -= 1;
                return Err("spawn refused".into());
            }
            procs.spawned.push(display);
            procs.alive.push(true);
            procs.killed.push(false);
            Ok(FakeChild {
                id: procs.spawned.len() - 1,
                procs: self.0.clone(),
            })
        }
    }

    #[derive(Default)]
    pub(crate) struct FakeFeed {
        pub(crate) queue: Rc<RefCell<VecDeque<Vec<u8>>>>,
        current: Vec<u8>,
    }

    impl Feed for FakeFeed {
        fn read_new(&mut self) -> Option<&[u8]> {
            self.current = self.queue.borrow_mut().pop_front()?;
            Some(&self.current)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{encode, helper::Fault};
    use super::fake::*;
    use super::*;
    use chroma_core::ipc::GridFrame;
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        cell::{Cell, RefCell},
        collections::VecDeque,
        rc::Rc,
    };

    struct Rig {
        t0: Instant,
        procs: Rc<RefCell<Procs>>,
        queue: Rc<RefCell<VecDeque<Vec<u8>>>>,
        watch: Watch<FakeLauncher, FakeFeed>,
    }

    fn rig() -> Rig {
        let t0 = Instant::now();
        let procs = Rc::new(RefCell::new(Procs::default()));
        let feed = FakeFeed::default();
        let queue = feed.queue.clone();
        let watch = Watch::new(FakeLauncher(procs.clone()), feed, t0);
        Rig {
            t0,
            procs,
            queue,
            watch,
        }
    }

    fn bytes(display: u32, frame: u64, state: CaptureState, fault: Option<Fault>) -> Vec<u8> {
        let mut grid = GridFrame {
            frame,
            state,
            display,
            resets: 0,
            ..Default::default()
        };
        grid.cells[0] = [10, 20, 30];
        let mut out = Vec::new();
        encode(&grid, fault, &mut out);
        out
    }

    impl Rig {
        fn at(&self, ms: u64) -> Instant {
            self.t0 + Duration::from_millis(ms)
        }
        fn send(&self, display: u32, frame: u64, state: CaptureState, fault: Option<Fault>) {
            self.queue
                .borrow_mut()
                .push_back(bytes(display, frame, state, fault));
        }
        /// Polls at `ms`, returning whether a grid was delivered.
        fn poll(&mut self, ms: u64) -> bool {
            let now = self.at(ms);
            self.watch.poll(now).is_some()
        }
        fn spawned(&self) -> Vec<usize> {
            self.procs.borrow().spawned.clone()
        }
        fn state(&self) -> String {
            self.watch.status().state
        }
        /// Simulates a helper that publishes a heartbeat every 250 ms from `from` to `to`.
        fn beat(&mut self, from: u64, to: u64, display: u32, state: CaptureState) {
            let mut ms = from;
            while ms <= to {
                self.send(display, 1, state, None);
                self.poll(ms);
                ms += 250;
            }
        }
    }

    #[test]
    fn want_spawns_and_running_frames_are_delivered() {
        let mut rig = rig();
        assert_eq!(rig.state(), "Off");
        rig.watch.want(Some(0), rig.at(0));
        assert_eq!(rig.spawned(), [0]);
        assert_eq!(rig.state(), "Starting");
        assert!(!rig.poll(10), "no frame yet");
        rig.send(0, 1, CaptureState::Running, None);
        let grid = rig.watch.poll(rig.at(20)).expect("fresh grid");
        assert_eq!(grid.len(), GRID_CELLS);
        assert_eq!(grid[0], [10, 20, 30]);
        assert_eq!(rig.state(), "Running");
        // Calling want again with the same display changes nothing.
        rig.watch.want(Some(0), rig.at(30));
        assert_eq!(rig.spawned(), [0]);
    }

    #[test]
    fn restart_waits_for_the_old_helper_to_exit() {
        let mut rig = rig();
        rig.watch.want(Some(0), rig.at(0));
        rig.send(0, 1, CaptureState::Running, None);
        assert!(rig.poll(10));
        rig.procs.borrow_mut().zombie_on_kill = true;
        rig.watch.restart(rig.at(20));
        assert!(rig.procs.borrow().killed[0]);
        rig.poll(100);
        assert_eq!(
            rig.spawned().len(),
            1,
            "old helper still holds the capture lock"
        );
        rig.procs.borrow_mut().alive[0] = false;
        rig.poll(200);
        assert_eq!(
            rig.spawned().len(),
            2,
            "replacement starts once the old one exited"
        );
        assert_eq!(
            rig.watch.status().resets,
            0,
            "a requested restart is not a failure"
        );
    }

    #[test]
    fn static_desktop_heartbeats_keep_the_grid_and_stale_grid_goes_dark() {
        let mut rig = rig();
        rig.watch.want(Some(0), rig.at(0));
        rig.beat(0, 5000, 0, CaptureState::Running);
        assert!(
            rig.poll(5100),
            "heartbeats with the same frame keep the grid"
        );
        // Helper silent for just over 1 s: dark, but not yet restarted.
        assert!(!rig.poll(6100));
        assert_eq!(rig.spawned().len(), 1);
    }

    #[test]
    fn a_held_up_caller_does_not_kill_a_beating_helper() {
        let mut rig = rig();
        rig.watch.want(Some(0), rig.at(0));
        rig.beat(0, 1000, 0, CaptureState::Running);
        // The engine was busy for 4 s; the helper kept writing.
        rig.send(0, 2, CaptureState::Running, None);
        rig.watch.want(Some(0), rig.at(5000));
        assert!(rig.poll(5000));
        assert_eq!(rig.spawned().len(), 1);
    }

    #[test]
    fn recovering_helper_holds_the_grid_for_one_second_then_goes_dark() {
        let mut rig = rig();
        rig.watch.want(Some(0), rig.at(0));
        rig.send(0, 1, CaptureState::Running, None);
        assert!(rig.poll(0));
        rig.send(0, 1, CaptureState::Recovering, Some(Fault::AccessLost));
        assert!(rig.poll(250), "brief recovery does not flash dark");
        rig.send(0, 1, CaptureState::Recovering, Some(Fault::AccessLost));
        assert!(rig.poll(500));
        rig.send(0, 1, CaptureState::Recovering, Some(Fault::AccessLost));
        assert!(!rig.poll(1000));
        assert_eq!(rig.state(), "Recovering");
        assert_eq!(rig.watch.status().error, Fault::AccessLost.message());
    }

    #[test]
    fn helper_reported_session_limit_is_unavailable_with_a_clear_error() {
        let mut rig = rig();
        rig.watch.want(Some(0), rig.at(0));
        rig.send(0, 0, CaptureState::Unavailable, Some(Fault::NotAvailable));
        assert!(!rig.poll(100));
        let status = rig.watch.status();
        assert_eq!(status.state, "Unavailable");
        assert!(status.error.contains("limit"), "{}", status.error);
        rig.send(0, 1, CaptureState::Running, None);
        assert!(rig.poll(200));
        assert_eq!(rig.watch.status().error, "");
    }

    #[test]
    fn silent_helper_is_killed_after_three_seconds_and_respawned_with_backoff() {
        let mut rig = rig();
        rig.watch.want(Some(0), rig.at(0));
        rig.send(0, 1, CaptureState::Running, None);
        rig.poll(0);
        // Hung: nothing more arrives. Not killed at 3 s, killed just after.
        rig.poll(3000);
        assert!(!rig.procs.borrow().killed[0]);
        rig.poll(3001);
        assert!(rig.procs.borrow().killed[0]);
        let status = rig.watch.status();
        assert_eq!(status.state, "Recovering");
        assert!(status.error.contains("stopped responding"));
        assert_eq!(status.resets, 1);
        // Respawn after the 1 s backoff, then 2 s, 4 s, ... capped at 30 s.
        let mut kill_at = 3001;
        for backoff in [1000, 2000, 4000, 8000, 16000, 30000, 30000] {
            let count = rig.spawned().len();
            rig.poll(kill_at + backoff - 1);
            assert_eq!(
                rig.spawned().len(),
                count,
                "too early for backoff {backoff}"
            );
            rig.poll(kill_at + backoff);
            assert_eq!(rig.spawned().len(), count + 1, "respawn after {backoff}");
            // The new helper never speaks either.
            kill_at += backoff + 3001;
            rig.poll(kill_at);
            assert!(*rig.procs.borrow().killed.last().unwrap());
        }
        assert_eq!(rig.watch.status().resets, 8);
    }

    #[test]
    fn exited_helper_is_respawned_and_backoff_resets_after_thirty_healthy_seconds() {
        let mut rig = rig();
        rig.watch.want(Some(0), rig.at(0));
        // Two quick crashes push the backoff to 4 s.
        for (crash_at, respawn_at) in [(100, 1100), (1200, 3200)] {
            let id = rig.spawned().len() - 1;
            rig.procs.borrow_mut().alive[id] = false;
            rig.poll(crash_at);
            assert_eq!(rig.state(), "Recovering");
            assert!(rig.watch.status().error.contains("exited"));
            rig.poll(respawn_at - 1);
            let count = rig.spawned().len();
            rig.poll(respawn_at);
            assert_eq!(rig.spawned().len(), count + 1);
        }
        // 30 s healthy...
        rig.beat(3200, 33_300, 0, CaptureState::Running);
        // ...then a crash is retried after 1 s again, not 4 s.
        let id = rig.spawned().len() - 1;
        rig.procs.borrow_mut().alive[id] = false;
        rig.poll(33_400);
        let count = rig.spawned().len();
        rig.poll(34_400);
        assert_eq!(rig.spawned().len(), count + 1);
    }

    #[test]
    fn unwanted_helper_lingers_five_seconds_and_can_be_reclaimed() {
        let mut rig = rig();
        rig.watch.want(Some(0), rig.at(0));
        rig.beat(0, 1000, 0, CaptureState::Running);
        rig.watch.want(None, rig.at(1000));
        rig.beat(1250, 3000, 0, CaptureState::Running);
        rig.watch.want(Some(0), rig.at(3000));
        rig.beat(3250, 9000, 0, CaptureState::Running);
        assert_eq!(rig.spawned().len(), 1, "reclaimed within the linger");
        assert!(!rig.procs.borrow().killed[0]);
        rig.watch.want(None, rig.at(9000));
        rig.beat(9250, 13_999, 0, CaptureState::Running);
        assert!(!rig.procs.borrow().killed[0]);
        rig.poll(14_000);
        assert!(rig.procs.borrow().killed[0]);
        assert_eq!(rig.state(), "Off");
        let status = rig.watch.status();
        assert_eq!((status.fps, status.helper_ram_mb), (0.0, 0.0));
        // Not respawned while unwanted.
        rig.poll(60_000);
        assert_eq!(rig.spawned().len(), 1);
    }

    #[test]
    fn display_change_restarts_the_helper_and_ignores_the_old_display() {
        let mut rig = rig();
        rig.watch.want(Some(0), rig.at(0));
        rig.beat(0, 500, 0, CaptureState::Running);
        rig.watch.want(Some(1), rig.at(600));
        assert!(rig.procs.borrow().killed[0]);
        assert_eq!(
            rig.spawned(),
            [0, 1],
            "old helper exited, new one started at once"
        );
        // A late frame from display 0 is not a heartbeat for the display 1 helper.
        rig.send(0, 5, CaptureState::Running, None);
        assert!(!rig.poll(700));
        rig.send(1, 1, CaptureState::Running, None);
        assert!(rig.poll(800));
        assert_eq!(rig.watch.status().display, 1);
        assert_eq!(
            rig.watch.status().resets,
            0,
            "a display change is not a reset"
        );
    }

    #[test]
    fn replacement_waits_for_a_killed_helper_to_exit_but_not_forever() {
        let mut rig = rig();
        rig.procs.borrow_mut().zombie_on_kill = true;
        rig.watch.want(Some(0), rig.at(0));
        rig.watch.want(Some(1), rig.at(100));
        assert_eq!(rig.spawned(), [0], "old helper still exiting");
        rig.poll(2000);
        assert_eq!(rig.spawned(), [0]);
        rig.poll(2100);
        assert_eq!(rig.spawned(), [0, 1]);
    }

    #[test]
    fn spawn_failures_are_retried_with_backoff() {
        let mut rig = rig();
        rig.procs.borrow_mut().fail_spawns = 2;
        rig.watch.want(Some(0), rig.at(0));
        assert_eq!(rig.state(), "Recovering");
        assert!(rig.watch.status().error.contains("spawn refused"));
        rig.poll(999);
        rig.poll(1000);
        assert!(rig.spawned().is_empty());
        rig.poll(2999);
        assert!(rig.spawned().is_empty());
        rig.poll(3000);
        assert_eq!(rig.spawned(), [0]);
    }

    #[test]
    fn fps_counts_new_pixel_frames_not_heartbeats_and_ram_is_sampled() {
        let mut rig = rig();
        rig.watch.want(Some(0), rig.at(0));
        for i in 0..=120u64 {
            rig.send(0, i + 1, CaptureState::Running, None);
            rig.poll(i * 1000 / 60);
        }
        let status = rig.watch.status();
        assert!((55.0..=65.0).contains(&status.fps), "{}", status.fps);
        assert_eq!(status.helper_ram_mb, 40.0);
        // Static desktop: heartbeats only.
        let mut ms = 2100;
        while ms < 4200 {
            rig.send(0, 121, CaptureState::Running, None);
            rig.poll(ms);
            ms += 250;
        }
        assert_eq!(rig.watch.status().fps, 0.0);
    }

    #[test]
    fn shutdown_kills_running_and_exiting_helpers() {
        let mut rig = rig();
        rig.procs.borrow_mut().zombie_on_kill = true;
        rig.watch.want(Some(0), rig.at(0));
        rig.watch.want(Some(1), rig.at(10));
        rig.poll(3000);
        rig.watch.shutdown();
        assert!(rig.procs.borrow().killed.iter().all(|k| *k));
    }

    #[test]
    fn supervisor_can_move_to_a_runtime_thread() {
        fn send<T: Send>() {}
        send::<Supervisor>();
    }

    // Counts heap allocations made by the current thread.
    struct Counting;

    thread_local! {
        static ALLOCATIONS: Cell<u64> = const { Cell::new(0) };
    }

    fn count() {
        let _ = ALLOCATIONS.try_with(|n| n.set(n.get() + 1));
    }

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count();
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            count();
            unsafe { System.alloc_zeroed(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            count();
            unsafe { System.realloc(ptr, layout, size) }
        }
    }

    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    #[test]
    fn steady_state_poll_allocates_nothing() {
        let name: &'static str = format!("test.grid.{}", std::process::id()).leak();
        let spec = (name, GridFrame::BYTES);
        let mut writer = Channel::open(name, GridFrame::BYTES).unwrap();
        let procs = Rc::new(RefCell::new(Procs::default()));
        let t0 = Instant::now();
        let mut watch = Watch::new(FakeLauncher(procs), ChannelFeed::new(spec), t0);
        watch.want(Some(0), t0);
        let mut frames = Vec::new();
        for i in 0..4u64 {
            frames.push(bytes(0, i + 1, CaptureState::Running, None));
        }
        frames.push(bytes(
            0,
            4,
            CaptureState::Recovering,
            Some(Fault::AccessLost),
        ));
        // Warm up: first read sizes the buffers, first sample runs.
        writer.write(&frames[0]).unwrap();
        assert!(watch.poll(t0 + Duration::from_millis(1)).is_some());
        // The counter sees allocations on this thread.
        let probe = ALLOCATIONS.with(Cell::get);
        drop(std::hint::black_box(vec![1u8; 64]));
        assert!(ALLOCATIONS.with(Cell::get) > probe);
        let before = ALLOCATIONS.with(Cell::get);
        for step in 2..400u64 {
            let now = t0 + Duration::from_millis(step * 16);
            if step % 2 == 0 {
                writer
                    .write(&frames[(step as usize / 2) % frames.len()])
                    .unwrap();
            }
            let _ = watch.poll(now);
        }
        let after = ALLOCATIONS.with(Cell::get);
        assert_eq!(after - before, 0, "poll allocated {} times", after - before);
    }
}
