//! Small Windows services for the engine: resource metrics, hot-plug and resume
//! notifications, console attachment for CLI flags, and a size-capped log file.

use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::Mutex,
    time::Instant,
};
use windows::{
    Win32::{
        Devices::{
            DeviceAndDriverInstallation::{
                CM_NOTIFY_ACTION, CM_NOTIFY_EVENT_DATA, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0,
                CM_NOTIFY_FILTER_0_0, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
                CM_Register_Notification, CR_SUCCESS, HCMNOTIFICATION,
            },
            HumanInterfaceDevice::GUID_DEVINTERFACE_HID,
        },
        Foundation::{FILETIME, HANDLE},
        System::{
            Console::{ATTACH_PARENT_PROCESS, AttachConsole},
            Power::{DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, PowerRegisterSuspendResumeNotification},
            ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS},
            Threading::{GetCurrentProcess, GetProcessTimes},
        },
        UI::WindowsAndMessaging::{
            DEVICE_NOTIFY_CALLBACK, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND,
        },
    },
    core::Error,
};

/// Attaches to the parent console so `--probe`/`--help` output is visible from a
/// terminal even though the engine is a GUI-subsystem (windowless) program.
pub fn attach_console() {
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

fn filetime(ft: FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

/// Task Manager style CPU% (all logical processors = 100%) and working set.
pub struct Meter {
    last_cpu_100ns: u64,
    last_wall: Instant,
    processors: f32,
    pub cpu: f32,
    pub ram_mb: f32,
    pub peak_ram_mb: f32,
}

impl Meter {
    pub fn new() -> Self {
        let processors = std::thread::available_parallelism().map_or(1, |n| n.get()) as f32;
        let mut meter = Self {
            last_cpu_100ns: 0,
            last_wall: Instant::now(),
            processors,
            cpu: 0.0,
            ram_mb: 0.0,
            peak_ram_mb: 0.0,
        };
        meter.last_cpu_100ns = process_cpu_100ns();
        meter.sample();
        meter.cpu = 0.0;
        meter
    }

    /// Updates `cpu` (since the previous call) and `ram_mb`.
    pub fn sample(&mut self) {
        let now_cpu = process_cpu_100ns();
        let wall = self.last_wall.elapsed().as_secs_f32();
        if wall > 0.05 {
            let used = now_cpu.saturating_sub(self.last_cpu_100ns) as f32 / 1e7;
            self.cpu = 100.0 * used / (wall * self.processors);
            self.last_cpu_100ns = now_cpu;
            self.last_wall = Instant::now();
        }
        let (ws, peak) = memory(unsafe { GetCurrentProcess() });
        self.ram_mb = ws;
        self.peak_ram_mb = peak;
    }
}

fn process_cpu_100ns() -> u64 {
    let (mut c, mut e, mut k, mut u) = Default::default();
    match unsafe { GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u) } {
        Ok(()) => filetime(k) + filetime(u),
        Err(_) => 0,
    }
}

/// Working set and peak working set of `process` in MiB.
pub fn memory(process: HANDLE) -> (f32, f32) {
    let mut counters = PROCESS_MEMORY_COUNTERS::default();
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    if unsafe { GetProcessMemoryInfo(process, &mut counters, size) }.is_err() {
        return (0.0, 0.0);
    }
    let mib = |bytes: usize| bytes as f32 / (1024.0 * 1024.0);
    (
        mib(counters.WorkingSetSize),
        mib(counters.PeakWorkingSetSize),
    )
}

/// Registration handles kept alive for the process lifetime.
pub struct Notifications {
    _hid: Option<HCMNOTIFICATION>,
    _power: Option<usize>,
}

type Callback = Box<dyn Fn() + Send + Sync>;

static ON_HOTPLUG: Mutex<Option<Callback>> = Mutex::new(None);
static ON_RESUME: Mutex<Option<Callback>> = Mutex::new(None);
static ON_SUSPEND: Mutex<Option<Callback>> = Mutex::new(None);

unsafe extern "system" fn hid_changed(
    _handle: HCMNOTIFICATION,
    _context: *const core::ffi::c_void,
    _action: CM_NOTIFY_ACTION,
    _data: *const CM_NOTIFY_EVENT_DATA,
    _size: u32,
) -> u32 {
    // Must return quickly: only signal an event.
    if let Ok(guard) = ON_HOTPLUG.lock()
        && let Some(callback) = guard.as_ref()
    {
        callback();
    }
    0
}

unsafe extern "system" fn power_changed(
    _context: *const core::ffi::c_void,
    kind: u32,
    _setting: *const core::ffi::c_void,
) -> u32 {
    let slot = match kind {
        PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND => &ON_RESUME,
        PBT_APMSUSPEND => &ON_SUSPEND,
        _ => return 0,
    };
    if let Ok(guard) = slot.lock()
        && let Some(callback) = guard.as_ref()
    {
        callback();
    }
    0
}

/// Subscribes to HID interface arrival/removal and system resume. Callbacks must only
/// signal (they run on system threads).
pub fn subscribe(
    on_hotplug: Callback,
    on_resume: Callback,
    on_suspend: Callback,
) -> (Notifications, Vec<String>) {
    *ON_HOTPLUG.lock().unwrap() = Some(on_hotplug);
    *ON_RESUME.lock().unwrap() = Some(on_resume);
    *ON_SUSPEND.lock().unwrap() = Some(on_suspend);
    let mut warnings = Vec::new();

    let filter = CM_NOTIFY_FILTER {
        cbSize: size_of::<CM_NOTIFY_FILTER>() as u32,
        FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
        u: CM_NOTIFY_FILTER_0 {
            DeviceInterface: CM_NOTIFY_FILTER_0_0 {
                ClassGuid: GUID_DEVINTERFACE_HID,
            },
        },
        ..Default::default()
    };
    let mut handle = HCMNOTIFICATION::default();
    let hid =
        match unsafe { CM_Register_Notification(&filter, None, Some(hid_changed), &mut handle) } {
            CR_SUCCESS => Some(handle),
            code => {
                warnings.push(format!(
                    "Device hot-plug notifications unavailable (CONFIGRET {})",
                    code.0
                ));
                None
            }
        };

    // The parameters must outlive the registration: leak one small struct.
    let params: &'static mut DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS =
        Box::leak(Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(power_changed),
            Context: std::ptr::null_mut(),
        }));
    let mut registration = std::ptr::null_mut();
    let result = unsafe {
        PowerRegisterSuspendResumeNotification(
            DEVICE_NOTIFY_CALLBACK,
            HANDLE(std::ptr::from_mut(params).cast()),
            &mut registration,
        )
    };
    let power = if result.is_ok() {
        Some(registration as usize)
    } else {
        warnings.push(format!(
            "Resume notifications unavailable ({})",
            Error::from(result.to_hresult()).message()
        ));
        None
    };
    (
        Notifications {
            _hid: hid,
            _power: power,
        },
        warnings,
    )
}

/// Append-only engine log in the state folder, capped at 256 KiB (one rollover).
pub struct Log {
    path: PathBuf,
}

impl Log {
    pub fn new() -> Self {
        Self {
            path: chroma_core::home().join("engine.log"),
        }
    }

    pub fn write(&self, line: &str) {
        if fs::metadata(&self.path).is_ok_and(|m| m.len() > 256 * 1024) {
            let _ = fs::rename(&self.path, self.path.with_extension("log.old"));
        }
        if let Ok(mut file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            let _ = writeln!(file, "{} {line}", chroma_core::now_ms());
        }
    }
}
