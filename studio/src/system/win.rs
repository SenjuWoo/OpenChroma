//! Thin Win32 wrappers used by `system`. Every handle is owned by an RAII guard.

use super::table::{self, Proc, ProcResult, Svc, Target};
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_CANCELLED, ERROR_FILE_NOT_FOUND, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA,
    ERROR_SERVICE_DOES_NOT_EXIST, ERROR_SERVICE_NOT_ACTIVE, ERROR_SUCCESS, GetLastError, HANDLE,
    HWND, INVALID_HANDLE_VALUE, LPARAM, STILL_ACTIVE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_SZ, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
    RegCloseKey, RegDeleteKeyValueW, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};
use windows_sys::Win32::System::Services::{
    ChangeServiceConfigW, QUERY_SERVICE_CONFIGW, QueryServiceConfigW, SERVICE_CHANGE_CONFIG,
    SERVICE_NO_CHANGE, SERVICE_QUERY_CONFIG, SERVICE_START, StartServiceW,
};
use windows_sys::Win32::System::Services::{
    CloseServiceHandle, ControlService, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
    QueryServiceStatusEx, SC_HANDLE, SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO,
    SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
    SERVICE_STATUS_PROCESS, SERVICE_STOP, SERVICE_STOP_PENDING, SERVICE_STOPPED,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetExitCodeProcess, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess,
    WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, PostMessageW, SW_HIDE, SW_SHOWNORMAL, WM_CLOSE,
};

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

pub fn win32_message(code: u32) -> String {
    std::io::Error::from_raw_os_error(code as i32).to_string()
}

fn last_error() -> u32 {
    unsafe { GetLastError() }
}

struct Handle(HANDLE);

impl Handle {
    fn new(h: HANDLE) -> Option<Self> {
        (!h.is_null() && h != INVALID_HANDLE_VALUE).then_some(Self(h))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct Sc(SC_HANDLE);

impl Sc {
    fn new(h: SC_HANDLE) -> Option<Self> {
        (!h.is_null()).then_some(Self(h))
    }
}

impl Drop for Sc {
    fn drop(&mut self) {
        unsafe { CloseServiceHandle(self.0) };
    }
}

// ---------------------------------------------------------------------------------------------
// Process snapshot and ownership

/// TOKEN_USER buffer (u64-aligned) of a token.
fn token_user(token: HANDLE) -> Option<Vec<u64>> {
    let mut needed = 0u32;
    let ok = unsafe { GetTokenInformation(token, TokenUser, null_mut(), 0, &mut needed) };
    if ok != 0 || last_error() != ERROR_INSUFFICIENT_BUFFER || needed == 0 {
        return None;
    }
    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            buf.as_mut_ptr().cast(),
            (buf.len() * 8) as u32,
            &mut needed,
        )
    };
    (ok != 0).then_some(buf)
}

fn process_user(process: HANDLE) -> Option<Vec<u64>> {
    let mut token: HANDLE = null_mut();
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        return None;
    }
    let token = Handle::new(token)?;
    token_user(token.0)
}

fn current_user() -> Option<&'static [u64]> {
    static ME: OnceLock<Option<Vec<u64>>> = OnceLock::new();
    ME.get_or_init(|| process_user(unsafe { GetCurrentProcess() }))
        .as_deref()
}

fn same_user(a: &[u64], b: &[u64]) -> bool {
    // SAFETY: both buffers were filled by GetTokenInformation(TokenUser); the SID pointers
    // point inside them.
    unsafe {
        let sa = (*(a.as_ptr() as *const TOKEN_USER)).User.Sid;
        let sb = (*(b.as_ptr() as *const TOKEN_USER)).User.Sid;
        EqualSid(sa, sb) != 0
    }
}

/// True when `pid` runs under the current user's account and its token is readable.
fn owned_by_me(pid: u32) -> bool {
    let Some(me) = current_user() else {
        return false;
    };
    let Some(h) = Handle::new(unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) })
    else {
        return false;
    };
    process_user(h.0).is_some_and(|other| same_user(me, &other))
}

/// Processes whose image name appears in the conflict table. Ownership is resolved only when
/// `resolve_owner` (the close path); the read-only snapshot leaves `mine` false.
pub fn processes(resolve_owner: bool) -> Vec<Proc> {
    let mut out = Vec::new();
    let Some(snap) = Handle::new(unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return out;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut ok = unsafe { Process32FirstW(snap.0, &mut entry) };
    while ok != 0 {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
        if table::spec_for_process(&name).is_some() {
            let pid = entry.th32ProcessID;
            out.push(Proc {
                pid,
                name,
                mine: resolve_owner && owned_by_me(pid),
            });
        }
        ok = unsafe { Process32NextW(snap.0, &mut entry) };
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Services

fn scm() -> Option<Sc> {
    Sc::new(unsafe { OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT) })
}

fn query_status(service: &Sc) -> Option<SERVICE_STATUS_PROCESS> {
    let mut status = SERVICE_STATUS_PROCESS::default();
    let mut needed = 0u32;
    let ok = unsafe {
        QueryServiceStatusEx(
            service.0,
            SC_STATUS_PROCESS_INFO,
            (&mut status as *mut SERVICE_STATUS_PROCESS).cast(),
            size_of::<SERVICE_STATUS_PROCESS>() as u32,
            &mut needed,
        )
    };
    (ok != 0).then_some(status)
}

/// Status of each named service (missing or unreadable services report "not running").
/// Needs only SC_MANAGER_CONNECT + SERVICE_QUERY_STATUS, which a standard user has.
pub fn service_states(names: &[&'static str]) -> Vec<Svc> {
    let manager = scm();
    names
        .iter()
        .map(|&name| {
            let status = manager.as_ref().and_then(|m| {
                let w = wide(name);
                let s = Sc::new(unsafe { OpenServiceW(m.0, w.as_ptr(), SERVICE_QUERY_STATUS) })?;
                query_status(&s)
            });
            match status {
                Some(s) if s.dwCurrentState == SERVICE_RUNNING => Svc {
                    name,
                    running: true,
                    pid: s.dwProcessId,
                },
                _ => Svc {
                    name,
                    running: false,
                    pid: 0,
                },
            }
        })
        .collect()
}

/// Sends SERVICE_CONTROL_STOP to `name` and waits up to `timeout` for SERVICE_STOPPED.
/// A service that does not exist or already stopped counts as stopped.
fn stop_service(manager: &Sc, name: &str, timeout: Duration) -> Result<(), String> {
    let w = wide(name);
    let Some(service) = Sc::new(unsafe {
        OpenServiceW(manager.0, w.as_ptr(), SERVICE_STOP | SERVICE_QUERY_STATUS)
    }) else {
        let e = last_error();
        return if e == ERROR_SERVICE_DOES_NOT_EXIST {
            Ok(())
        } else {
            Err(format!("{name}: {}", win32_message(e)))
        };
    };
    let mut status = SERVICE_STATUS::default();
    if unsafe { QueryServiceStatus(service.0, &mut status) } == 0 {
        return Err(format!("{name}: {}", win32_message(last_error())));
    }
    if status.dwCurrentState == SERVICE_STOPPED {
        return Ok(());
    }
    if status.dwCurrentState != SERVICE_STOP_PENDING
        && unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut status) } == 0
    {
        let e = last_error();
        if e != ERROR_SERVICE_NOT_ACTIVE {
            return Err(format!("{name}: {}", win32_message(e)));
        }
    }
    let deadline = Instant::now() + timeout;
    loop {
        if unsafe { QueryServiceStatus(service.0, &mut status) } == 0 {
            return Err(format!("{name}: {}", win32_message(last_error())));
        }
        if status.dwCurrentState == SERVICE_STOPPED {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{name}: did not stop within {} s",
                timeout.as_secs()
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The service's start type (2 automatic, 3 manual, 4 disabled), or None if unreadable.
/// Needs only SERVICE_QUERY_CONFIG, which a standard user has.
pub fn service_start_type(name: &str) -> Option<u32> {
    let manager = scm()?;
    let w = wide(name);
    let service = Sc::new(unsafe { OpenServiceW(manager.0, w.as_ptr(), SERVICE_QUERY_CONFIG) })?;
    // QUERY_SERVICE_CONFIGW plus its strings fits comfortably in 8 KiB.
    let mut buf = vec![0u64; 1024];
    let mut needed = 0u32;
    let ok = unsafe {
        QueryServiceConfigW(
            service.0,
            buf.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>(),
            (buf.len() * 8) as u32,
            &mut needed,
        )
    };
    (ok != 0).then(|| unsafe { (*buf.as_ptr().cast::<QUERY_SERVICE_CONFIGW>()).dwStartType })
}

/// Sets the start type (elevated). Returns the previous one.
pub fn set_service_start_type(name: &str, start: u32) -> Result<u32, String> {
    let previous =
        service_start_type(name).ok_or_else(|| format!("{name}: cannot read its settings"))?;
    let manager = scm().ok_or_else(|| win32_message(last_error()))?;
    let w = wide(name);
    let service = Sc::new(unsafe { OpenServiceW(manager.0, w.as_ptr(), SERVICE_CHANGE_CONFIG) })
        .ok_or_else(|| format!("{name}: {}", win32_message(last_error())))?;
    let ok = unsafe {
        ChangeServiceConfigW(
            service.0,
            SERVICE_NO_CHANGE,
            start,
            SERVICE_NO_CHANGE,
            null(),
            null(),
            null_mut(),
            null(),
            null(),
            null(),
            null(),
        )
    };
    if ok == 0 {
        return Err(format!("{name}: {}", win32_message(last_error())));
    }
    Ok(previous)
}

/// Starts a service (elevated). Already running counts as success.
pub fn start_service(name: &str) -> Result<(), String> {
    let manager = scm().ok_or_else(|| win32_message(last_error()))?;
    let w = wide(name);
    let service = Sc::new(unsafe { OpenServiceW(manager.0, w.as_ptr(), SERVICE_START) })
        .ok_or_else(|| format!("{name}: {}", win32_message(last_error())))?;
    if unsafe { StartServiceW(service.0, 0, null()) } == 0 {
        let e = last_error();
        // ERROR_SERVICE_ALREADY_RUNNING
        if e != 1056 {
            return Err(format!("{name}: {}", win32_message(e)));
        }
    }
    Ok(())
}

/// Stops one service (elevated).
pub fn stop_one(name: &str, timeout: Duration) -> Result<(), String> {
    let manager = scm().ok_or_else(|| win32_message(last_error()))?;
    stop_service(&manager, name, timeout)
}

/// Stops each service in turn; returns how many ended up stopped.
pub fn stop_services(names: &[&str], per_service: Duration) -> usize {
    let Some(manager) = scm() else {
        return 0;
    };
    names
        .iter()
        .filter(|name| stop_service(&manager, name, per_service).is_ok())
        .count()
}

// ---------------------------------------------------------------------------------------------
// Closing user-level processes

struct EnumState<'a> {
    pids: &'a [u32],
    posted: usize,
}

unsafe extern "system" fn post_close(hwnd: HWND, lparam: LPARAM) -> i32 {
    // SAFETY: `lparam` is the `EnumState` passed to EnumWindows below, alive for the call.
    let state = unsafe { &mut *(lparam as *mut EnumState) };
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid != 0 && state.pids.contains(&pid) && unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) } != 0 {
        state.posted += 1;
    }
    1
}

/// WM_CLOSE to the targets' top-level windows, wait up to `grace`, then TerminateProcess for
/// survivors. Processes that cannot be opened for termination are left alone.
pub fn close_processes(targets: &[Target], grace: Duration) -> Vec<ProcResult> {
    let access = PROCESS_TERMINATE | PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION;
    let mut results = vec![ProcResult::Closed; targets.len()];
    let mut open: Vec<(usize, Handle)> = Vec::new();
    for (i, t) in targets.iter().enumerate() {
        match Handle::new(unsafe { OpenProcess(access, 0, t.pid) }) {
            Some(h) => open.push((i, h)),
            None => results[i] = ProcResult::NotOpened(last_error()),
        }
    }
    if open.is_empty() {
        return results;
    }

    let pids: Vec<u32> = open.iter().map(|(i, _)| targets[*i].pid).collect();
    let mut state = EnumState {
        pids: &pids,
        posted: 0,
    };
    unsafe { EnumWindows(Some(post_close), &mut state as *mut EnumState as LPARAM) };
    let posted = state.posted;

    // Only wait for a graceful exit when some window got the message.
    let deadline = Instant::now() + if posted > 0 { grace } else { Duration::ZERO };
    let mut survivors = Vec::new();
    for (i, h) in open {
        let left = deadline.saturating_duration_since(Instant::now());
        if unsafe { WaitForSingleObject(h.0, left.as_millis() as u32) } == WAIT_OBJECT_0 {
            results[i] = ProcResult::Closed;
        } else {
            survivors.push((i, h));
        }
    }
    for (i, h) in survivors {
        if unsafe { TerminateProcess(h.0, 1) } == 0 {
            let e = last_error();
            // It may have exited between the wait and the call.
            results[i] = if unsafe { WaitForSingleObject(h.0, 0) } == WAIT_OBJECT_0 {
                ProcResult::Closed
            } else {
                ProcResult::Survived(e)
            };
        } else if unsafe { WaitForSingleObject(h.0, 2000) } == WAIT_OBJECT_0 {
            results[i] = ProcResult::Terminated;
        } else {
            results[i] = ProcResult::Survived(0);
        }
    }
    results
}

// ---------------------------------------------------------------------------------------------
// Elevated helper

pub enum ElevateError {
    /// The user declined the UAC prompt.
    Declined,
    Failed(String),
}

/// Runs `exe params` elevated (one UAC prompt) and waits up to `timeout` for its exit code.
pub fn run_elevated(exe: &OsStr, params: &str, timeout: Duration) -> Result<i32, ElevateError> {
    // ShellExecuteEx may delegate to shell extensions; COM must be initialised on this thread.
    let hr = unsafe {
        CoInitializeEx(
            null(),
            (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
        )
    };
    let result = run_elevated_inner(exe, params, timeout);
    if hr >= 0 {
        unsafe { CoUninitialize() };
    }
    result
}

fn run_elevated_inner(exe: &OsStr, params: &str, timeout: Duration) -> Result<i32, ElevateError> {
    let verb = wide("runas");
    let file = wide(exe);
    let params = wide(params);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: params.as_ptr(),
        nShow: SW_HIDE,
        ..Default::default()
    };
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        let e = last_error();
        return Err(if e == ERROR_CANCELLED {
            ElevateError::Declined
        } else {
            ElevateError::Failed(win32_message(e))
        });
    }
    let Some(process) = Handle::new(info.hProcess) else {
        return Err(ElevateError::Failed(
            "the elevated helper started without a process handle".into(),
        ));
    };
    match unsafe { WaitForSingleObject(process.0, timeout.as_millis() as u32) } {
        WAIT_OBJECT_0 => {}
        WAIT_TIMEOUT => {
            return Err(ElevateError::Failed(format!(
                "the elevated helper did not finish within {} s",
                timeout.as_secs()
            )));
        }
        _ => return Err(ElevateError::Failed(win32_message(last_error()))),
    }
    let mut code = 0u32;
    if unsafe { GetExitCodeProcess(process.0, &mut code) } == 0 || code == STILL_ACTIVE as u32 {
        return Err(ElevateError::Failed(
            "could not read the elevated helper's exit code".into(),
        ));
    }
    Ok(code as i32)
}

// ---------------------------------------------------------------------------------------------
// HKCU Run value

pub fn read_run_value(name: &str) -> Option<String> {
    let key = wide(RUN_KEY);
    let value = wide(name);
    let mut buf: Vec<u16> = vec![0; 300];
    for _ in 0..4 {
        let mut bytes = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        match rc {
            ERROR_SUCCESS => {
                buf.truncate(bytes as usize / 2);
                while buf.last() == Some(&0) {
                    buf.pop();
                }
                return Some(String::from_utf16_lossy(&buf));
            }
            ERROR_MORE_DATA => buf.resize((bytes as usize).div_ceil(2) + 1, 0),
            _ => return None,
        }
    }
    None
}

pub fn write_run_value(name: &str, data: &OsStr) -> Result<(), String> {
    let key = wide(RUN_KEY);
    let value = wide(name);
    let data = wide(data);
    let rc = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            REG_SZ,
            data.as_ptr().cast(),
            (data.len() * 2) as u32,
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!(
            "Could not write the startup entry: {}",
            win32_message(rc)
        ))
    }
}

/// Deletes only the named value; a missing value is fine.
pub fn delete_run_value(name: &str) -> Result<(), String> {
    let key = wide(RUN_KEY);
    let value = wide(name);
    let rc = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) };
    if rc == ERROR_SUCCESS || rc == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!(
            "Could not remove the startup entry: {}",
            win32_message(rc)
        ))
    }
}

// ---------------------------------------------------------------------------------------------
// Shell

pub fn shell_open(target: &str) {
    let verb = wide("open");
    let file = wide(target);
    unsafe {
        ShellExecuteW(
            null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        )
    };
}

// ---------------------------------------------------------------------------------------------
// Tray icon visibility (Windows 11 keeps new tray icons in the overflow menu)

const NOTIFY_KEY: &str = r"Control Panel\NotifyIconSettings";

pub struct NotifyEntry {
    /// Subkey name under `NotifyIconSettings`.
    pub key: String,
    /// The user (or Windows) already decided whether it shows on the taskbar.
    pub has_promoted: bool,
}

fn reg_string(root: HKEY, key: &[u16], name: &str) -> Option<String> {
    let name = wide(name);
    let mut buf = vec![0u16; 1024];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: buffer and size describe `buf`.
    let rc = unsafe {
        RegGetValueW(
            root,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    buf.truncate(bytes as usize / 2);
    while buf.last() == Some(&0) {
        buf.pop();
    }
    Some(String::from_utf16_lossy(&buf))
}

/// Whether a `NotifyIconSettings` path names `exe`. Windows writes paths inside known
/// folders as `{folder GUID}\rest`, so those match on the rest.
pub fn notify_path_matches(entry: &str, exe: &str) -> bool {
    let (entry, exe) = (entry.to_lowercase(), exe.to_lowercase());
    if entry == exe {
        return true;
    }
    match (entry.starts_with('{'), entry.find('}')) {
        (true, Some(end)) => {
            let rest = &entry[end + 1..];
            rest.starts_with('\\') && exe.ends_with(rest)
        }
        _ => false,
    }
}

/// The shell's record for the tray icon of `exe`, once Windows has created it.
pub fn notify_icon_entry(exe: &std::path::Path) -> Option<NotifyEntry> {
    let exe = exe.display().to_string();
    let root_key = wide(NOTIFY_KEY);
    let mut root: HKEY = null_mut();
    // SAFETY: out pointer; closed below.
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, root_key.as_ptr(), 0, KEY_READ, &mut root) }
        != ERROR_SUCCESS
    {
        return None;
    }
    let mut found = None;
    for index in 0.. {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        // SAFETY: buffer and length describe `name`.
        let rc = unsafe {
            RegEnumKeyExW(
                root,
                index,
                name.as_mut_ptr(),
                &mut len,
                null(),
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        if rc != ERROR_SUCCESS {
            break;
        }
        let sub = String::from_utf16_lossy(&name[..len as usize]);
        let key = wide(format!("{NOTIFY_KEY}\\{sub}"));
        if reg_string(HKEY_CURRENT_USER, &key, "ExecutablePath")
            .is_some_and(|p| notify_path_matches(&p, &exe))
        {
            let value = wide("IsPromoted");
            let mut data = 0u32;
            let mut size = 4u32;
            // SAFETY: 4-byte buffer.
            let has_promoted = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    value.as_ptr(),
                    RRF_RT_REG_DWORD,
                    null_mut(),
                    (&mut data as *mut u32).cast(),
                    &mut size,
                )
            } == ERROR_SUCCESS;
            found = Some(NotifyEntry {
                key: sub,
                has_promoted,
            });
            break;
        }
    }
    unsafe { RegCloseKey(root) };
    found
}

pub fn set_notify_icon_promoted(sub: &str) -> Result<(), String> {
    let key = wide(format!("{NOTIFY_KEY}\\{sub}"));
    let value = wide("IsPromoted");
    let one = 1u32;
    // SAFETY: 4-byte value.
    let rc = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            REG_DWORD,
            (&one as *const u32).cast(),
            4,
        )
    };
    if rc == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(win32_message(rc))
    }
}

// ---------------------------------------------------------------------------------------------
// Start menu shortcut

/// Writes a `.lnk` at `lnk` that opens `target` (its folder as working directory and its
/// first icon).
pub fn create_shortcut(lnk: &std::path::Path, target: &std::path::Path) -> Result<(), String> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};
    let _com = super::task::Com::enter()?;
    let dir = target.parent().unwrap_or(target);
    // SAFETY: COM calls on interfaces owned by this function; strings outlive the calls.
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
        link.SetPath(&HSTRING::from(target.as_os_str()))
            .map_err(|e| e.message())?;
        link.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))
            .map_err(|e| e.message())?;
        link.SetDescription(&HSTRING::from("RGB lighting for all your devices"))
            .map_err(|e| e.message())?;
        link.SetIconLocation(&HSTRING::from(target.as_os_str()), 0)
            .map_err(|e| e.message())?;
        let file: IPersistFile = link.cast().map_err(|e| e.message())?;
        file.Save(&HSTRING::from(lnk.as_os_str()), true)
            .map_err(|e| e.message())
    }
}

#[cfg(test)]
mod notify_tests {
    use super::notify_path_matches;

    #[test]
    fn notify_paths_match_plain_and_known_folder_forms() {
        let exe = r"C:\Program Files\OpenChroma\openchroma-agent.exe";
        assert!(notify_path_matches(exe, exe));
        assert!(notify_path_matches(
            r"{6D809377-6AF0-444B-8957-A3773F02200E}\OpenChroma\openchroma-agent.exe",
            exe
        ));
        assert!(!notify_path_matches(
            r"{6D809377-6AF0-444B-8957-A3773F02200E}\Other\openchroma-agent.exe",
            exe
        ));
        assert!(!notify_path_matches(r"Z:\x\openchroma-agent.exe", exe));
    }
}
