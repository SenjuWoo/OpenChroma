//! OpenChroma as an installed Windows app (ADR-029): files in Program Files, a Start
//! entry (so Windows Search finds it), an entry in Settings > Apps with an uninstaller,
//! the sign-in task for the engine plus the tray's sign-in entry, and settings in
//! `%LOCALAPPDATA%\OpenChroma`.
//!
//! Program Files, not a per-user folder: the engine runs with administrator rights at
//! sign-in, so its executable must sit where only administrators can write.
//!
//! The user-level half (`--install`, `--uninstall`) asks, shows progress and runs the
//! administrator half (`--install-elevated`, `--uninstall-elevated`) through one UAC
//! prompt. The uninstaller first copies itself to the temp folder, so the program folder
//! can be deleted while it runs. Only the folder from [`install_dir`] is ever deleted.

use super::{
    AGENT_EXE, ENGINE_EXE, RUN_VALUE, TASK_NAME, TRAY_RUN_VALUE, dialog, signed_in_user, table,
    task, win,
};
use chroma_core::ipc;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, ERROR_SUCCESS};
use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE,
    REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegGetValueW,
    RegSetValueExW,
};
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, DETACHED_PROCESS, GetCurrentProcessId,
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_LocalAppData, FOLDERID_ProgramFiles, SHGetKnownFolderPath,
};
use windows_sys::core::GUID;

pub const STUDIO_EXE: &str = "OpenChroma.exe";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const APP_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenChroma";
const SHORTCUT: &str = "OpenChroma.lnk";
const REPO: &str = "https://github.com/SenjuWoo/OpenChroma";
/// Program files: (path inside the folder, required).
const FILES: [(&str, bool); 8] = [
    (STUDIO_EXE, true),
    (ENGINE_EXE, true),
    (AGENT_EXE, true),
    ("README.md", false),
    ("CHANGELOG.md", false),
    ("LICENSE", false),
    ("licenses/pawnio-modules/COPYING", false),
    ("licenses/pawnio-modules/README.txt", false),
];
const STOP_WAIT: Duration = Duration::from_secs(8);
const ELEVATED_TIMEOUT: Duration = Duration::from_secs(180);
const SETTINGS_FILE: &str = "settings.json";

pub const EXIT_OK: i32 = 0;
pub const EXIT_FAILED: i32 = 1;
pub const EXIT_DECLINED: i32 = 2;
pub const EXIT_CANCELLED: i32 = 3;

enum Failure {
    Declined,
    Failed(String),
}

impl From<String> for Failure {
    fn from(s: String) -> Self {
        Failure::Failed(s)
    }
}

// ---------------------------------------------------------------------------------------------
// Where things live

fn known_folder(id: &GUID) -> Option<PathBuf> {
    let mut raw = null_mut();
    // SAFETY: out pointer; the returned buffer is freed with CoTaskMemFree below.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, null_mut(), &mut raw) };
    if hr < 0 || raw.is_null() {
        return None;
    }
    // SAFETY: SHGetKnownFolderPath returns a NUL-terminated wide string.
    let path = unsafe {
        let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
        String::from_utf16_lossy(std::slice::from_raw_parts(raw, len))
    };
    unsafe { CoTaskMemFree(raw.cast()) };
    Some(PathBuf::from(path))
}

/// `C:\Program Files\OpenChroma`.
pub fn install_dir() -> Option<PathBuf> {
    known_folder(&FOLDERID_ProgramFiles).map(|p| p.join("OpenChroma"))
}

/// `%LOCALAPPDATA%\OpenChroma`: the installed app's settings.
fn local_home() -> Option<PathBuf> {
    known_folder(&FOLDERID_LocalAppData).map(|p| p.join("OpenChroma"))
}

fn shortcut_path() -> Option<PathBuf> {
    known_folder(&FOLDERID_CommonPrograms).map(|p| p.join(SHORTCUT))
}

fn same_dir(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    };
    norm(a) == norm(b)
}

fn inside(path: &Path, dir: &Path) -> bool {
    let dir = dir.to_string_lossy().trim_end_matches('\\').to_lowercase() + "\\";
    path.to_string_lossy().to_lowercase().starts_with(&dir)
}

fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

/// True when this copy runs from the install folder.
pub fn is_installed_copy() -> bool {
    matches!((exe_dir(), install_dir()), (Some(a), Some(b)) if same_dir(&a, &b))
}

/// The installed version from the Apps entry.
pub fn installed_version() -> Option<String> {
    let key = win::wide(APP_KEY);
    let name = win::wide("DisplayVersion");
    let mut buf = [0u16; 64];
    let mut bytes = size_of_val(&buf) as u32;
    // SAFETY: buffer and size describe `buf`.
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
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
    let len = (bytes as usize / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..len]);
    let s = s.trim_end_matches('\0').trim();
    (!s.is_empty()).then(|| s.to_string())
}

fn arg_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn has(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

/// `major.minor.patch` for comparisons; missing parts count as 0.
fn version_key(v: &str) -> (u32, u32, u32) {
    let mut p = v
        .split(['.', '-', '+'])
        .map(|x| x.trim().parse::<u32>().unwrap_or(0));
    (
        p.next().unwrap_or(0),
        p.next().unwrap_or(0),
        p.next().unwrap_or(0),
    )
}

/// The confirmation title and text for installing `VERSION` over `installed`.
fn confirm_text(installed: Option<&str>) -> (String, String) {
    let body = "OpenChroma goes to Program Files and shows up in Start and in Settings > Apps. \
                Your lighting settings are kept.\n\nWindows asks for administrator approval \
                once.";
    let title = match installed {
        None => format!("Install OpenChroma {VERSION}?"),
        Some(v) if version_key(v) == version_key(VERSION) => {
            format!("Reinstall OpenChroma {VERSION}?")
        }
        Some(v) if version_key(v) < version_key(VERSION) => {
            format!("Update OpenChroma {v} to {VERSION}?")
        }
        Some(v) => format!("Replace OpenChroma {v} with the older {VERSION}?"),
    };
    (title, body.to_string())
}

/// The text of the first `<tag>` element, with XML entities decoded.
fn xml_element(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = xml.find(&open)? + open.len();
    let end = start + xml[start..].find(&format!("</{tag}>"))?;
    Some(
        xml[start..end]
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace("&apos;", "'")
            .replace("&amp;", "&"),
    )
}

/// The folder after `--home "..."` in a command line.
fn home_from_args(line: &str) -> Option<PathBuf> {
    let rest = &line[line.find("--home \"")? + 8..];
    let end = rest.find('"')?;
    (end > 0).then(|| PathBuf::from(&rest[..end]))
}

// ---------------------------------------------------------------------------------------------
// Processes

/// Asks running OpenChroma processes to quit and waits for them. Events are signalled
/// only for roles that run: an auto-reset event set with nobody waiting would make the
/// next process of that role quit at start.
fn stop_running() {
    let roles = [
        (ipc::agent_running as fn() -> bool, ipc::EVENT_AGENT_QUIT),
        (ipc::studio_open, ipc::EVENT_STUDIO_QUIT),
        (ipc::engine_running, ipc::EVENT_STOP),
    ];
    for (running, event) in roles {
        if running() {
            let _ = ipc::signal(event);
        }
    }
    let deadline = Instant::now() + STOP_WAIT;
    while Instant::now() < deadline && roles.iter().any(|(running, _)| running()) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn image_path(pid: u32) -> Option<PathBuf> {
    // SAFETY: handle closed below; buffer and length describe `buf`.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(h);
        (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

/// Ends (administrator side) every process started from `dir`, and any OpenChroma engine
/// or tray still running elsewhere (an older copy), except this process and `keep` (the
/// user-level installer, which runs from `dir` when the installed copy reinstalls itself).
fn end_processes(dir: &Path, keep: u32) {
    let me = unsafe { GetCurrentProcessId() };
    // SAFETY: snapshot handle closed below.
    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap.is_null() || snap as isize == -1 {
        return;
    }
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut victims = Vec::new();
    let mut ok = unsafe { Process32FirstW(snap, &mut entry) };
    while ok != 0 {
        let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
        let pid = entry.th32ProcessID;
        if pid != me && pid != keep {
            let ours = name == ENGINE_EXE || name == AGENT_EXE;
            let here = image_path(pid).is_some_and(|p| inside(&p, dir));
            if ours || here {
                victims.push(pid);
            }
        }
        ok = unsafe { Process32NextW(snap, &mut entry) };
    }
    unsafe { CloseHandle(snap) };
    for pid in victims {
        // SAFETY: handle closed below.
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE | 0x0010_0000, 0, pid); // | SYNCHRONIZE
            if !h.is_null() {
                TerminateProcess(h, 0);
                WaitForSingleObject(h, 3000);
                CloseHandle(h);
            }
        }
    }
}

/// The OpenChroma programs running before an install or uninstall stopped them.
#[derive(Default)]
struct Running {
    engine: bool,
    engine_exe: Option<PathBuf>,
    agent: Option<PathBuf>,
    studio: Option<PathBuf>,
}

impl Running {
    fn capture() -> Self {
        let me = unsafe { GetCurrentProcessId() };
        let mut out = Running {
            engine: ipc::engine_running(),
            ..Default::default()
        };
        // SAFETY: snapshot handle closed below.
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap.is_null() || snap as isize == -1 {
            return out;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = unsafe { Process32FirstW(snap, &mut entry) };
        while ok != 0 {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
            let pid = entry.th32ProcessID;
            let slot = match name.as_str() {
                ENGINE_EXE => Some(&mut out.engine_exe),
                AGENT_EXE => Some(&mut out.agent),
                "openchroma.exe" if pid != me => Some(&mut out.studio),
                _ => None,
            };
            if let Some(slot) = slot
                && slot.is_none()
            {
                *slot = image_path(pid);
            }
            ok = unsafe { Process32NextW(snap, &mut entry) };
        }
        unsafe { CloseHandle(snap) };
        out
    }

    /// Folders the running programs came from: a ZIP copy keeps its settings beside them.
    fn state_dirs(&self) -> Vec<PathBuf> {
        [&self.studio, &self.agent, &self.engine_exe]
            .into_iter()
            .flatten()
            .filter_map(|exe| exe.parent().map(|d| d.join("state")))
            .collect()
    }

    /// Starts again what was stopped, after an install or uninstall did not go ahead.
    fn restore(&self) {
        if self.engine && !ipc::engine_running() {
            let by_task = task::exists(TASK_NAME) && task::run(TASK_NAME);
            if !by_task && let Some(engine) = &self.engine_exe {
                let _ = spawn(engine, &[]);
            }
        }
        if let Some(agent) = &self.agent
            && !ipc::agent_running()
        {
            // The tray's own sign-in entry knows its settings folder.
            let home = win::read_run_value(TRAY_RUN_VALUE).and_then(|line| {
                let same = table::parse_run_value(&line).is_some_and(|p| same_dir(&p, agent));
                same.then(|| home_from_args(&line)).flatten()
            });
            let _ = match &home {
                Some(h) => spawn(agent, &["--home".as_ref(), h.as_os_str()]),
                None => spawn(agent, &[]),
            };
        }
        if let Some(studio) = &self.studio
            && !ipc::studio_open()
        {
            let _ = Command::new(studio).spawn();
        }
    }
}

fn spawn(exe: &Path, args: &[&std::ffi::OsStr]) -> std::io::Result<()> {
    let run = |flags: u32| {
        Command::new(exe)
            .args(args)
            .current_dir(exe.parent().unwrap_or(exe))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    let base = CREATE_NO_WINDOW | DETACHED_PROCESS;
    run(base | CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| run(base))
        .map(drop)
}

/// Starts the installed engine (through its sign-in task when there is one) and tray.
fn start_installed(dir: &Path, home: &Path) {
    let home_os = home.as_os_str();
    if !ipc::engine_running() {
        let deadline = Instant::now() + Duration::from_secs(4);
        if task::exists(TASK_NAME) && task::run(TASK_NAME) {
            while !ipc::engine_running() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        if !ipc::engine_running() {
            let _ = spawn(&dir.join(ENGINE_EXE), &["--home".as_ref(), home_os]);
        }
    }
    if !ipc::agent_running() {
        let agent = dir.join(AGENT_EXE);
        if spawn(&agent, &["--home".as_ref(), home_os]).is_ok() {
            promote_tray_icon(&agent);
        }
    }
}

/// Shows the tray icon on the taskbar instead of in the overflow menu, once: Windows
/// records each tray app under `Control Panel\NotifyIconSettings` when its icon first
/// appears. A choice the user made there later (the value exists) is left alone.
fn promote_tray_icon(agent: &Path) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(found) = win::notify_icon_entry(agent) {
            if !found.has_promoted {
                let _ = win::set_notify_icon_promoted(&found.key);
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

// ---------------------------------------------------------------------------------------------
// Settings migration

/// Copies an older copy's settings into the installed app's folder when that folder has
/// none yet. Looks where an older copy kept them: the sign-in task's `--home`, the tray's
/// sign-in entry, next to an older engine in the Run key, beside the copies that were
/// running, and next to this program.
fn migrate_settings(home: &Path, src: &Path, running: &[PathBuf]) {
    if home.join(SETTINGS_FILE).is_file() {
        return;
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(args) = task::xml(TASK_NAME).and_then(|x| xml_element(&x, "Arguments")) {
        candidates.extend(home_from_args(&args));
    }
    if let Some(line) = win::read_run_value(TRAY_RUN_VALUE) {
        candidates.extend(home_from_args(&line));
    }
    if let Some(engine) = win::read_run_value(RUN_VALUE)
        .as_deref()
        .and_then(table::parse_run_value)
    {
        candidates.extend(engine.parent().map(|d| d.join("state")));
    }
    candidates.extend(running.iter().cloned());
    candidates.push(src.join("state"));
    if let Some(from) = candidates
        .into_iter()
        .find(|c| !same_dir(c, home) && c.join(SETTINGS_FILE).is_file())
    {
        let _ = copy_tree(&from, home);
    }
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() && !entry.file_name().eq_ignore_ascii_case("engine.log") {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Install

/// `--install [--quiet] [--no-autostart] [--no-launch] [--report <file>]`, run as the
/// user from the folder holding the new files (the setup's temp folder, an unpacked
/// ZIP, or a build folder).
pub fn install_main(args: &[String]) -> i32 {
    dialog::dpi_aware();
    let quiet = has(args, "--quiet");
    let report = arg_value(args, "--report").map(PathBuf::from);
    let finish = |code: i32, title: &str, msg: &str| {
        if let Some(r) = &report {
            let _ = fs::write(r, msg);
        } else if !quiet {
            dialog::message(title, msg, code != EXIT_DECLINED);
        }
        code
    };
    let (Some(dir), Some(home), Some(src)) = (install_dir(), local_home(), exe_dir()) else {
        return finish(
            EXIT_FAILED,
            "OpenChroma wasn't installed",
            "Windows did not report the Program Files or app data folder.",
        );
    };
    // A new install starts with Windows; an update keeps what the user chose before.
    let configured = task::exists(TASK_NAME) || win::read_run_value(TRAY_RUN_VALUE).is_some();
    let mut autostart =
        !has(args, "--no-autostart") && (configured || installed_version().is_none());
    if !quiet {
        let (title, body) = confirm_text(installed_version().as_deref());
        match dialog::confirm(
            &title,
            &body,
            "Install",
            Some(("Start OpenChroma when I sign in", autostart)),
        ) {
            Some(on) => autostart = on,
            None => return EXIT_CANCELLED,
        }
    }
    let work = || install(&dir, &home, &src, autostart);
    let result = if quiet {
        work()
    } else {
        dialog::progress(
            "Installing OpenChroma...",
            "Windows asks for administrator approval once.",
            work,
        )
    };
    match result {
        Ok(()) => {
            if !has(args, "--no-launch") {
                let _ = spawn(&dir.join(STUDIO_EXE), &[]);
            }
            EXIT_OK
        }
        Err(Failure::Declined) => finish(
            EXIT_DECLINED,
            "OpenChroma wasn't installed",
            "Administrator approval was declined, so nothing was changed. Lighting is back on.",
        ),
        Err(Failure::Failed(msg)) => finish(EXIT_FAILED, "OpenChroma wasn't installed", &msg),
    }
}

fn install(dir: &Path, home: &Path, src: &Path, autostart: bool) -> Result<(), Failure> {
    let user = signed_in_user()?;
    let text = |p: &Path| p.display().to_string();
    for p in [text(src), text(home), text(dir)] {
        if !table::plain_arg(&p) {
            return Err(format!("This folder can't be used: {p}").into());
        }
    }
    fs::create_dir_all(home).map_err(|e| format!("Couldn't create {}: {e}", home.display()))?;
    let running = Running::capture();
    // Stop first: a closing studio saves pending edits, which the migration must see.
    stop_running();
    migrate_settings(home, src, &running.state_dirs());
    let result = elevate_install(home, src, autostart, &user);
    if result.is_err() {
        running.restore();
    }
    result?;
    // The tray's sign-in entry; the old engine-only entry goes (the task starts the engine).
    let _ = win::delete_run_value(RUN_VALUE);
    let mut tray_entry = Ok(());
    if autostart {
        let mut line = table::quote_run_value(dir.join(AGENT_EXE).as_os_str());
        line.push(format!(" --home \"{}\"", home.display()));
        tray_entry = win::write_run_value(TRAY_RUN_VALUE, &line);
    } else {
        let _ = win::delete_run_value(TRAY_RUN_VALUE);
    }
    // Lighting comes back whatever happened to the sign-in entry.
    start_installed(dir, home);
    tray_entry.map_err(|e| {
        format!("OpenChroma is installed and running, but the tray won't start at sign-in: {e}")
            .into()
    })
}

fn elevate_install(home: &Path, src: &Path, autostart: bool, user: &str) -> Result<(), Failure> {
    let report = home.join("install-report.txt");
    let _ = fs::remove_file(&report);
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let params = format!(
        "--install-elevated --from \"{}\" --settings \"{}\" --user \"{user}\" --report \"{}\" --keep {}{}",
        src.display(),
        home.display(),
        report.display(),
        unsafe { GetCurrentProcessId() },
        if autostart { "" } else { " --no-autostart" },
    );
    match win::run_elevated(exe.as_os_str(), &params, ELEVATED_TIMEOUT) {
        Ok(0) => {}
        Ok(code) => {
            let why = fs::read_to_string(&report).unwrap_or_default();
            let _ = fs::remove_file(&report);
            return Err(if why.trim().is_empty() {
                format!("The administrator step failed (code {code}).")
            } else {
                why
            }
            .into());
        }
        Err(win::ElevateError::Declined) => return Err(Failure::Declined),
        Err(win::ElevateError::Failed(e)) => {
            return Err(format!("The administrator step failed: {e}").into());
        }
    }
    Ok(())
}

/// `--install-elevated --from <dir> --settings <dir> --user <DOMAIN\user> --report <file>
/// [--no-autostart]`: the administrator half. Writes the reason for a failure to the
/// report file.
pub fn install_elevated_main(args: &[String]) -> i32 {
    let report = arg_value(args, "--report").map(PathBuf::from);
    let fail = |msg: String| {
        if let Some(r) = &report {
            let _ = fs::write(r, msg);
        }
        EXIT_FAILED
    };
    let (Some(from), Some(home), Some(user)) = (
        arg_value(args, "--from"),
        arg_value(args, "--settings"),
        arg_value(args, "--user"),
    ) else {
        return fail("The administrator step was started without its folders.".into());
    };
    if ![from, home, user].iter().all(|a| table::plain_arg(a)) || !user.contains('\\') {
        return fail("The administrator step got an unusable folder or user name.".into());
    }
    let Some(dir) = install_dir() else {
        return fail("Windows did not report the Program Files folder.".into());
    };
    let from = PathBuf::from(from);
    if let Some((missing, _)) = FILES
        .iter()
        .find(|(f, required)| *required && !from.join(f).is_file())
    {
        return fail(format!("{missing} is missing next to the installer."));
    }
    let keep = arg_value(args, "--keep")
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    end_processes(&dir, keep);
    let size = if same_dir(&from, &dir) {
        folder_size(&dir)
    } else {
        match copy_files(&from, &dir) {
            Ok(bytes) => bytes,
            Err(e) => return fail(e),
        }
    };
    if let Err(e) = write_app_entry(&dir, size) {
        return fail(e);
    }
    if let Err(e) = shortcut_path()
        .ok_or_else(|| "Windows did not report the Start menu folder.".to_string())
        .and_then(|lnk| win::create_shortcut(&lnk, &dir.join(STUDIO_EXE)))
    {
        return fail(format!("Couldn't add OpenChroma to Start: {e}"));
    }
    let result = if has(args, "--no-autostart") {
        task::delete(TASK_NAME)
    } else {
        let engine = dir.join(ENGINE_EXE).display().to_string();
        let xml = table::task_xml(
            user,
            &engine,
            &format!("--home \"{home}\""),
            &dir.display().to_string(),
        );
        task::register(TASK_NAME, &xml)
    };
    match result {
        Ok(()) => EXIT_OK,
        Err(e) => fail(format!("Couldn't set up the sign-in task: {e}")),
    }
}

fn folder_size(dir: &Path) -> u64 {
    FILES
        .iter()
        .filter_map(|(f, _)| fs::metadata(dir.join(f)).ok())
        .map(|m| m.len())
        .sum()
}

/// Deletes now, or at the next restart when the file is still in use.
fn delete_soon(path: &Path) {
    if fs::remove_file(path).is_err() {
        let wide = win::wide(path);
        // SAFETY: NUL-terminated path; a null target schedules deletion.
        unsafe { MoveFileExW(wide.as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
    }
}

/// Copies the program files into `dir`. A file still in use is renamed aside (allowed
/// while it runs) and deleted at the next restart. Returns the bytes copied.
fn copy_files(from: &Path, dir: &Path) -> Result<u64, String> {
    fs::create_dir_all(dir).map_err(|e| format!("Couldn't create {}: {e}", dir.display()))?;
    // Leftovers from an update that ran while files were in use.
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            if e.file_name().to_string_lossy().ends_with(".old") {
                delete_soon(&e.path());
            }
        }
    }
    let mut total = 0;
    for (name, required) in FILES {
        let src = from.join(name);
        if !src.is_file() {
            if required {
                return Err(format!("{name} is missing next to the installer."));
            }
            continue;
        }
        let dst = dir.join(name);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let fresh = dst.with_file_name(format!("{}.new", file_name(&dst)));
        retry(|| fs::copy(&src, &fresh).map(|n| total += n))
            .map_err(|e| format!("Couldn't copy {name}: {e}"))?;
        if dst.exists() && retry(|| fs::remove_file(&dst)).is_err() {
            let aside = dst.with_file_name(format!("{}.old", file_name(&dst)));
            let _ = fs::remove_file(&aside);
            fs::rename(&dst, &aside).map_err(|e| format!("{name} is in use: {e}"))?;
            delete_soon(&aside);
        }
        retry(|| fs::rename(&fresh, &dst)).map_err(|e| format!("Couldn't place {name}: {e}"))?;
    }
    Ok(total)
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Retries briefly: antivirus scanners hold new executables for a moment.
fn retry<T>(mut op: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    let mut tries = 0;
    loop {
        match op() {
            Ok(v) => return Ok(v),
            Err(e) if tries >= 15 => return Err(e),
            Err(_) => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// The Settings > Apps entry (machine-wide, as the program folder is).
fn write_app_entry(dir: &Path, bytes: u64) -> Result<(), String> {
    let exe = dir.join(STUDIO_EXE).display().to_string();
    let strings = [
        ("DisplayName", "OpenChroma".to_string()),
        ("DisplayVersion", VERSION.to_string()),
        ("Publisher", "OpenChroma".to_string()),
        ("DisplayIcon", format!("{exe},0")),
        ("InstallLocation", dir.display().to_string()),
        ("UninstallString", format!("\"{exe}\" --uninstall")),
        (
            "QuietUninstallString",
            format!("\"{exe}\" --uninstall --quiet"),
        ),
        ("URLInfoAbout", REPO.to_string()),
        ("HelpLink", format!("{REPO}/issues")),
        ("URLUpdateInfo", format!("{REPO}/releases")),
    ];
    let dwords = [
        ("NoModify", 1u32),
        ("NoRepair", 1),
        ("EstimatedSize", (bytes / 1024) as u32),
    ];
    let key = win::wide(APP_KEY);
    let mut hkey: HKEY = null_mut();
    // SAFETY: out pointer; the key is closed below.
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE | KEY_WOW64_64KEY,
            null(),
            &mut hkey,
            null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!(
            "Couldn't add OpenChroma to Apps: {}",
            win::win32_message(rc)
        ));
    }
    let mut failed = 0;
    for (name, value) in &strings {
        let (name, data) = (win::wide(name), win::wide(value));
        // SAFETY: open key; data points at `data`.
        failed |= unsafe {
            RegSetValueExW(
                hkey,
                name.as_ptr(),
                0,
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        };
    }
    for (name, value) in dwords {
        let name = win::wide(name);
        // SAFETY: open key; 4-byte value.
        failed |= unsafe {
            RegSetValueExW(
                hkey,
                name.as_ptr(),
                0,
                REG_DWORD,
                (&value as *const u32).cast(),
                4,
            )
        };
    }
    unsafe { RegCloseKey(hkey) };
    if failed != ERROR_SUCCESS {
        return Err("Couldn't write the Apps entry.".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Uninstall

/// `--uninstall [--quiet]` from Settings > Apps. Copies itself to the temp folder and
/// continues from there (`--relocated`), so the program folder can be removed.
pub fn uninstall_main(args: &[String]) -> i32 {
    dialog::dpi_aware();
    let quiet = has(args, "--quiet");
    if !has(args, "--relocated") {
        let tmp = std::env::temp_dir().join(format!("OpenChroma-Uninstall-{}.exe", unsafe {
            GetCurrentProcessId()
        }));
        let copied = std::env::current_exe().and_then(|exe| fs::copy(exe, &tmp));
        let mut next: Vec<&std::ffi::OsStr> = vec!["--uninstall".as_ref(), "--relocated".as_ref()];
        if quiet {
            next.push("--quiet".as_ref());
        }
        // Hand off without waiting: this copy runs from the folder being removed and must
        // exit for it to go (the usual uninstaller pattern; the temp copy reports results).
        let started = copied.and_then(|_| spawn(&tmp, &next));
        return match started {
            Ok(()) => EXIT_OK,
            Err(e) => {
                if !quiet {
                    dialog::message("OpenChroma wasn't removed", &e.to_string(), true);
                }
                EXIT_FAILED
            }
        };
    }
    let code = uninstall_relocated(quiet);
    delete_self_later();
    code
}

fn uninstall_relocated(quiet: bool) -> i32 {
    let (Some(home), Ok(exe)) = (local_home(), std::env::current_exe()) else {
        return EXIT_FAILED;
    };
    let mut delete_settings = false;
    if !quiet {
        match dialog::confirm(
            "Uninstall OpenChroma?",
            "Removes OpenChroma, its Start entry and its sign-in task. Lighting services \
             OpenChroma turned off are turned back on.",
            "Uninstall",
            Some(("Also delete my lighting settings", false)),
        ) {
            Some(on) => delete_settings = on,
            None => return EXIT_CANCELLED,
        }
    }
    let report = std::env::temp_dir().join(format!("OpenChroma-Uninstall-{}.txt", unsafe {
        GetCurrentProcessId()
    }));
    let work = || -> Result<(), Failure> {
        stop_running();
        if !table::plain_arg(&home.display().to_string()) {
            return Err("The settings folder path is unusable.".to_string().into());
        }
        let params = format!(
            "--home \"{}\" --uninstall-elevated --report \"{}\"",
            home.display(),
            report.display()
        );
        match win::run_elevated(exe.as_os_str(), &params, ELEVATED_TIMEOUT) {
            Ok(0) => {}
            Ok(code) => {
                let why = fs::read_to_string(&report).unwrap_or_default();
                return Err(if why.trim().is_empty() {
                    format!("The administrator step failed (code {code}).")
                } else {
                    why
                }
                .into());
            }
            Err(win::ElevateError::Declined) => return Err(Failure::Declined),
            Err(win::ElevateError::Failed(e)) => return Err(e.into()),
        }
        let _ = win::delete_run_value(TRAY_RUN_VALUE);
        let _ = win::delete_run_value(RUN_VALUE);
        if delete_settings {
            let _ = fs::remove_dir_all(&home);
        }
        Ok(())
    };
    let running = Running::capture();
    let result = if quiet {
        work()
    } else {
        dialog::progress("Removing OpenChroma...", "This takes a few seconds.", work)
    };
    if result.is_err() {
        running.restore();
    }
    let _ = fs::remove_file(&report);
    match result {
        Ok(()) => {
            if !quiet {
                dialog::message(
                    "OpenChroma was removed",
                    if delete_settings {
                        "Your lighting settings were deleted too."
                    } else {
                        "Your lighting settings stay in your app data folder, for a later install."
                    },
                    false,
                );
            }
            EXIT_OK
        }
        Err(Failure::Declined) => {
            if !quiet {
                dialog::message(
                    "OpenChroma wasn't removed",
                    "Administrator approval was declined, so OpenChroma stays installed.",
                    false,
                );
            }
            EXIT_DECLINED
        }
        Err(Failure::Failed(e)) => {
            if !quiet {
                dialog::message("OpenChroma wasn't fully removed", &e, true);
            }
            EXIT_FAILED
        }
    }
}

/// `--uninstall-elevated --report <file>` (with `--home` already applied): restores
/// vendor services OpenChroma turned off, removes the task, the Start entry, the Apps
/// entry and the program folder.
pub fn uninstall_elevated_main(args: &[String]) -> i32 {
    let report = arg_value(args, "--report").map(PathBuf::from);
    let Some(dir) = install_dir() else {
        return EXIT_FAILED;
    };
    let ids: Vec<String> = table::SPECS.iter().map(|s| s.id.to_string()).collect();
    let mut problems = Vec::new();
    match super::kept_off_record() {
        // An unreadable record can't be acted on; say so and go on, so it never blocks
        // removal for good.
        Err(e) => problems.push(format!(
            "{e}. Check the lighting services of other apps in the Services app."
        )),
        Ok(_) => {
            let _ = super::restore_services_elevated(&ids);
            if !super::kept_off().is_empty() {
                // Keep OpenChroma, so its Restore button stays available for another try.
                if let Some(r) = &report {
                    let _ = fs::write(
                        r,
                        "A vendor lighting service OpenChroma turned off could not be turned back \
                         on, so nothing was removed. Use Restore in OpenChroma's Other lighting \
                         apps panel, then uninstall again.",
                    );
                }
                return EXIT_FAILED;
            }
        }
    }
    if let Err(e) = task::delete(TASK_NAME) {
        problems.push(format!("The sign-in task stayed: {e}"));
    }
    end_processes(&dir, 0);
    if let Some(lnk) = shortcut_path() {
        let _ = fs::remove_file(lnk);
    }
    let key = win::wide(APP_KEY);
    // SAFETY: NUL-terminated key path under HKLM.
    unsafe { RegDeleteTreeW(HKEY_LOCAL_MACHINE, key.as_ptr()) };
    if dir.exists() && retry(|| fs::remove_dir_all(&dir)).is_err() {
        remove_at_restart(&dir);
    }
    if problems.is_empty() {
        EXIT_OK
    } else {
        if let Some(r) = &report {
            let _ = fs::write(r, problems.join("\n"));
        }
        EXIT_FAILED
    }
}

/// Schedules whatever is left of `dir` for deletion at the next restart.
fn remove_at_restart(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                remove_at_restart(&p);
            } else {
                delete_soon(&p);
            }
        }
    }
    let wide = win::wide(dir);
    // SAFETY: as in `delete_soon`; an empty folder is removed at restart.
    unsafe { MoveFileExW(wide.as_ptr(), null(), MOVEFILE_DELAY_UNTIL_REBOOT) };
}

/// Removes this temporary uninstaller copy shortly after it exits.
fn delete_self_later() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if !table::plain_arg(&exe.display().to_string()) {
        return;
    }
    let _ = Command::new("cmd.exe")
        .raw_arg(format!(
            "/d /c ping -n 3 127.0.0.1 >nul & del /f /q \"{}\"",
            exe.display()
        ))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn();
}

// ---------------------------------------------------------------------------------------------
// From the studio

/// Runs this copy's installer (Settings > Install). The installer closes the studio and
/// opens the installed one.
pub fn start_install() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Command::new(exe)
        .arg("--install")
        .spawn()
        .map(drop)
        .map_err(|e| format!("Couldn't start the installer: {e}"))
}

/// Opens the uninstaller of the installed copy.
pub fn start_uninstall() -> Result<(), String> {
    let exe = install_dir()
        .map(|d| d.join(STUDIO_EXE))
        .ok_or("Windows did not report the Program Files folder.")?;
    Command::new(exe)
        .arg("--uninstall")
        .spawn()
        .map(drop)
        .map_err(|e| format!("Couldn't start the uninstaller: {e}"))
}

/// Repairs sign-in entries left by older versions, from the copy the sign-in task
/// starts: the tray's entry was missing when start-up had been turned on before the tray
/// existed, and an engine-only Run entry is redundant beside the task.
pub fn repair_autostart() {
    let Some(here) = exe_dir() else { return };
    let Some(command) = task::xml(TASK_NAME).and_then(|x| xml_element(&x, "Command")) else {
        return;
    };
    let Some(task_dir) = Path::new(&command).parent() else {
        return;
    };
    if !same_dir(task_dir, &here) {
        return;
    }
    let _ = win::delete_run_value(RUN_VALUE);
    let tray_ok = win::read_run_value(TRAY_RUN_VALUE)
        .as_deref()
        .and_then(table::parse_run_value)
        .is_some_and(|p| p.is_file());
    if !tray_ok {
        let _ = super::set_tray_autostart(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare_numerically() {
        assert!(version_key("0.10.0") > version_key("0.9.9"));
        assert_eq!(version_key("0.5.0"), (0, 5, 0));
        assert_eq!(version_key("1.2"), (1, 2, 0));
    }

    #[test]
    fn confirm_text_names_update_and_downgrade() {
        assert!(confirm_text(None).0.starts_with("Install OpenChroma"));
        assert!(
            confirm_text(Some("0.0.1"))
                .0
                .starts_with("Update OpenChroma 0.0.1")
        );
        assert!(confirm_text(Some(VERSION)).0.starts_with("Reinstall"));
        assert!(confirm_text(Some("999.0.0")).0.contains("older"));
    }

    #[test]
    fn task_arguments_give_the_home_folder() {
        let xml = r#"<Exec><Command>C:\A&amp;B\openchroma-engine.exe</Command><Arguments>--home &quot;D:\My apps\state&quot;</Arguments></Exec>"#;
        let args = xml_element(xml, "Arguments").unwrap();
        assert_eq!(
            home_from_args(&args),
            Some(PathBuf::from(r"D:\My apps\state"))
        );
        assert_eq!(
            xml_element(xml, "Command").unwrap(),
            r"C:\A&B\openchroma-engine.exe"
        );
        let run = r#""C:\x\openchroma-agent.exe" --home "C:\Users\u\AppData\Local\OpenChroma""#;
        assert_eq!(
            home_from_args(run),
            Some(PathBuf::from(r"C:\Users\u\AppData\Local\OpenChroma"))
        );
        assert_eq!(home_from_args("--home \"\""), None);
        assert_eq!(home_from_args("nothing"), None);
    }

    #[test]
    fn folder_checks_ignore_case_and_trailing_separators() {
        assert!(same_dir(
            Path::new(r"C:\Program Files\OpenChroma\"),
            Path::new(r"c:\program files\openchroma")
        ));
        assert!(inside(
            Path::new(r"C:\Program Files\OpenChroma\OpenChroma.exe"),
            Path::new(r"C:\Program Files\OpenChroma")
        ));
        assert!(!inside(
            Path::new(r"C:\Program Files\OpenChroma2\x.exe"),
            Path::new(r"C:\Program Files\OpenChroma")
        ));
    }

    #[test]
    fn required_files_are_the_three_programs() {
        let required: Vec<_> = FILES.iter().filter(|f| f.1).map(|f| f.0).collect();
        assert_eq!(required, [STUDIO_EXE, ENGINE_EXE, AGENT_EXE]);
    }
}
