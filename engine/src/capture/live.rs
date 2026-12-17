//! Live checks against the real desktop. Read-only: duplicates display 0 and never
//! changes display settings. Run with
//! `cargo build -p chroma-engine && cargo test -p chroma-engine live -- --ignored --nocapture`.
//!
//! `OPENCHROMA_ENGINE_EXE` overrides the helper binary path. `OPENCHROMA_LIVE_ANIMATION`
//! may name a PowerShell script that animates a window; it runs during the moving phase.

use super::{Supervisor, displays};
use chroma_core::{bus::Instance, ipc::ROLE_ENGINE};
use std::{
    path::PathBuf,
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::Win32::{
    Foundation::CloseHandle,
    System::{
        Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
        },
        Threading::{OpenThread, SuspendThread, THREAD_SUSPEND_RESUME},
    },
};

/// Asks Windows to keep (and turn) the display on while this thread runs: Desktop
/// Duplication delivers no frames while the monitor sleeps. Settings are not changed.
fn keep_display_on() {
    use windows::Win32::System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, SetThreadExecutionState,
    };
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED) };
    sleep(Duration::from_secs(2));
}

fn engine_exe() -> PathBuf {
    if let Ok(path) = std::env::var("OPENCHROMA_ENGINE_EXE") {
        return path.into();
    }
    let exe = std::env::current_exe().unwrap();
    exe.ancestors()
        .map(|dir| dir.join("openchroma-engine.exe"))
        .find(|path| path.is_file())
        .expect("build openchroma-engine first")
}

struct Seen {
    grids: u32,
    polls: u32,
    fps: Vec<f32>,
    cpu_percent: f64,
    cpu_core_percent: f64,
    ram_mb: f32,
    poll_max: Duration,
}

/// Polls at ~60 Hz for `secs`, printing one status line per second.
fn observe(supervisor: &mut Supervisor, label: &str, secs: u64) -> Seen {
    let start = Instant::now();
    let cpu_start = supervisor.helper_cpu();
    let cycles_start = supervisor.helper_cycles();
    let mut seen = Seen {
        grids: 0,
        polls: 0,
        fps: Vec::new(),
        cpu_percent: 0.0,
        cpu_core_percent: 0.0,
        ram_mb: 0.0,
        poll_max: Duration::ZERO,
    };
    let mut next_line = start + Duration::from_secs(1);
    while start.elapsed() < Duration::from_secs(secs) {
        let before = Instant::now();
        let grid = supervisor.poll().is_some();
        seen.poll_max = seen.poll_max.max(before.elapsed());
        seen.polls += 1;
        seen.grids += u32::from(grid);
        if Instant::now() >= next_line {
            let status = supervisor.status();
            println!(
                "[{label} {:>4.1}s] state={} fps={:.1} ram={:.1} MB resets={} grid={} error='{}'",
                start.elapsed().as_secs_f32(),
                status.state,
                status.fps,
                status.helper_ram_mb,
                status.resets,
                grid,
                status.error
            );
            seen.fps.push(status.fps);
            seen.ram_mb = status.helper_ram_mb;
            next_line += Duration::from_secs(1);
        }
        sleep(Duration::from_millis(16));
    }
    if let (Some(a), Some(b)) = (cpu_start, supervisor.helper_cpu()) {
        let wall = start.elapsed().as_secs_f64();
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        seen.cpu_core_percent = (b - a).as_secs_f64() / wall * 100.0;
        seen.cpu_percent = seen.cpu_core_percent / cores;
    }
    if let (Some(a), Some(b)) = (cycles_start, supervisor.helper_cycles()) {
        let per_second = (b - a) as f64 / start.elapsed().as_secs_f64();
        let mhz: f64 = std::env::var("OPENCHROMA_CPU_MHZ")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        if mhz > 0.0 {
            let core = per_second / (mhz * 1e6) * 100.0;
            println!(
                "[{label}] helper {:.2} Mcycles/s = {core:.3} % of one {mhz} MHz core = {:.4} % \
                 of the machine",
                per_second / 1e6,
                core / cores
            );
        } else {
            println!("[{label}] helper {:.2} Mcycles/s", per_second / 1e6);
        }
    }
    let mean = seen.fps.iter().skip(1).sum::<f32>() / (seen.fps.len().max(2) - 1) as f32;
    println!(
        "[{label}] grids {}/{} polls, mean fps {mean:.1}, helper CPU {:.3} % (Task Manager) / \
         {:.2} % of one core, RAM {:.1} MB, slowest poll {:?}",
        seen.grids, seen.polls, seen.cpu_percent, seen.cpu_core_percent, seen.ram_mb, seen.poll_max
    );
    seen
}

/// Waits until the supervisor delivers a grid from a helper other than `old_pid`.
fn wait_for_new_helper(supervisor: &mut Supervisor, old_pid: u32, limit: Duration) -> Duration {
    let start = Instant::now();
    while start.elapsed() < limit {
        if supervisor.poll().is_some() && supervisor.helper_pid().is_some_and(|pid| pid != old_pid)
        {
            return start.elapsed();
        }
        sleep(Duration::from_millis(16));
    }
    panic!(
        "no grid from a new helper within {limit:?}: {:?}",
        supervisor.status()
    );
}

/// Suspends every thread of `pid`: the helper looks exactly like one stuck in a driver.
fn freeze(pid: u32) {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).unwrap();
        let mut entry = THREADENTRY32 {
            dwSize: size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut more = Thread32First(snapshot, &mut entry).is_ok();
        while more {
            if entry.th32OwnerProcessID == pid
                && let Ok(thread) = OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID)
            {
                SuspendThread(thread);
                let _ = CloseHandle(thread);
            }
            more = Thread32Next(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
}

#[test]
#[ignore = "live: duplicates the real desktop; build openchroma-engine first"]
fn live_helper_supervision_on_display_zero() {
    let engine = Instance::acquire(ROLE_ENGINE).expect("an engine is already running");
    keep_display_on();
    println!("displays: {:?}", displays());
    let mut supervisor = Supervisor::with_program(engine_exe());

    let start = Instant::now();
    supervisor.want(Some(0));
    while supervisor.poll().is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{:?}",
            supervisor.status()
        );
        sleep(Duration::from_millis(16));
    }
    println!("first grid after {:?}", start.elapsed());

    let still = observe(&mut supervisor, "static", 10);
    assert!(
        still.grids * 10 >= still.polls * 9,
        "static desktop keeps the grid"
    );

    if let Ok(script) = std::env::var("OPENCHROMA_LIVE_ANIMATION") {
        let mut animation = Command::new("powershell")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", &script])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("animation script");
        sleep(Duration::from_millis(1500));
        let moving = observe(&mut supervisor, "moving", 10);
        let _ = animation.kill();
        let _ = animation.wait();
        assert!(moving.grids * 10 >= moving.polls * 9);
    }

    let pid = supervisor.helper_pid().unwrap();
    let killed = Command::new("taskkill")
        .args(["/F", "/PID", &pid.to_string()])
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(killed.success());
    let back = wait_for_new_helper(&mut supervisor, pid, Duration::from_secs(10));
    println!(
        "killed helper {pid}: new helper {:?} delivering after {back:?}, status {:?}",
        supervisor.helper_pid(),
        supervisor.status()
    );

    let pid = supervisor.helper_pid().unwrap();
    freeze(pid);
    let frozen = Instant::now();
    let mut dark_after = None;
    let back = loop {
        let grid = supervisor.poll().is_some();
        if !grid && dark_after.is_none() {
            dark_after = Some(frozen.elapsed());
        }
        if grid && supervisor.helper_pid().is_some_and(|p| p != pid) {
            break frozen.elapsed();
        }
        assert!(
            frozen.elapsed() < Duration::from_secs(15),
            "{:?}",
            supervisor.status()
        );
        sleep(Duration::from_millis(16));
    };
    println!(
        "froze helper {pid}: dark after {dark_after:?}, new helper delivering after {back:?}, \
         status {:?}",
        supervisor.status()
    );
    observe(&mut supervisor, "after", 3);

    // The job object and the 1 s engine check both end the helper; test the check alone.
    drop(supervisor);
    sleep(Duration::from_millis(500));
    let mut orphan = Command::new(engine_exe())
        .args(["--capture", "0"])
        .spawn()
        .unwrap();
    sleep(Duration::from_millis(1500));
    assert!(
        orphan.try_wait().unwrap().is_none(),
        "helper runs while the engine does"
    );
    drop(engine);
    let gone = Instant::now();
    let code = loop {
        if let Some(status) = orphan.try_wait().unwrap() {
            break status.code();
        }
        assert!(
            gone.elapsed() < Duration::from_secs(5),
            "helper outlived the engine"
        );
        sleep(Duration::from_millis(10));
    };
    println!(
        "helper exited {:?} after the engine went away (code {code:?})",
        gone.elapsed()
    );
}
