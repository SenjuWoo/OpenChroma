//! Windows integration for the studio: engine launch, autostart, competing RGB software.
//!
//! CONTRACT (fixed; the UI is written against it). All functions are safe to call from
//! the UI thread except `close_conflicts`, which may take a few seconds (call it from a
//! background thread). Vendor service start types change only through the opt-in
//! "keep off" action, which records the previous value and has a restore (ADR-014).
//!
//! Spec: docs/DECISIONS.md ADR-002 (Dynamic Lighting) and ADR-009 (conflicts). The conflict
//! table, matching and all text live in `system/table.rs` (pure, tested); Win32 calls live in
//! `system/win.rs`.

mod dialog;
mod install;
mod table;
mod task;
mod win;

pub use install::{
    install_elevated_main, install_main, installed_version, is_installed_copy, repair_autostart,
    start_install, start_uninstall, uninstall_elevated_main, uninstall_main,
};

use std::ffi::OsStr;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use table::Line;
use windows_sys::Win32::System::Threading::{
    CREATE_BREAKAWAY_FROM_JOB, CREATE_NO_WINDOW, DETACHED_PROCESS,
};

/// A known program or service that also drives RGB hardware.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// Stable id: "lghub", "razer", "signalrgb", "aura", "openrgb", "icue", "mystic".
    pub id: &'static str,
    /// Display name, e.g. "Logitech G HUB".
    pub name: &'static str,
    /// Devices it may fight over, e.g. "G560 speakers".
    pub affects: &'static str,
    /// What the user loses while it is closed, e.g. "G HUB macros and DPI overlays".
    pub loses: &'static str,
    /// Running processes/services found right now (count).
    pub running: usize,
    /// True when stopping it needs administrator approval (a Windows service).
    pub needs_admin: bool,
    /// True when it has a Windows service that can be kept off across restarts.
    pub can_keep_off: bool,
}

/// A vendor lighting service OpenChroma turned off permanently, with an undo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptOff {
    pub id: &'static str,
    pub name: &'static str,
    pub services: Vec<&'static str>,
}

const RUN_VALUE: &str = "OpenChroma";
/// Per-user sign-in entry for the unprivileged tray agent (ADR-015 item 2).
const TRAY_RUN_VALUE: &str = "OpenChroma Tray";
const AGENT_EXE: &str = "openchroma-agent.exe";
const TASK_NAME: &str = "OpenChroma Engine";
const KEPT_OFF_FILE: &str = "turned-off-services.json";
const SERVICE_DISABLED: u32 = 4;
const SERVICE_AUTO_START: u32 = 2;
const ENGINE_EXE: &str = "openchroma-engine.exe";
const CLOSE_GRACE: Duration = Duration::from_secs(3);
const ELEVATED_TIMEOUT: Duration = Duration::from_secs(30);
const SERVICE_STOP_TIMEOUT: Duration = Duration::from_secs(10);
const ENGINE_START_TIMEOUT: Duration = Duration::from_secs(2);

/// Read-only snapshot of competing RGB software. Cheap enough to call every few seconds.
pub fn conflicts() -> Vec<Conflict> {
    let procs = win::processes(false);
    let svcs = win::service_states(&table::all_services());
    table::match_conflicts(&procs, &svcs)
}

/// Closes the given conflicts for this session only. User-level programs get WM_CLOSE,
/// then are terminated after 3 s. Services are stopped through one UAC prompt that runs
/// `OpenChroma.exe --stop-services <ids>`. Returns a human-readable summary.
pub fn close_conflicts(ids: &[&str]) -> Result<String, String> {
    let specs = table::specs_for(ids);
    if specs.is_empty() {
        return if ids.is_empty() {
            Ok("Nothing to close.".into())
        } else {
            Err(format!("Unknown program: {}.", ids.join(", ")))
        };
    }
    let procs = win::processes(true);
    let svcs = win::service_states(&table::all_services());
    let plan = table::plan_close(&specs, &procs, &svcs);
    let index = |id: &str| plan.specs.iter().position(|s| s.id == id).unwrap_or(0);

    // 1. User-level programs owned by this user.
    let results = win::close_processes(&plan.close, CLOSE_GRACE);
    let mut lines: Vec<Line> = Vec::new();
    for (i, spec) in plan.specs.iter().enumerate() {
        let mine: Vec<_> = plan
            .close
            .iter()
            .zip(&results)
            .filter(|(t, _)| t.spec == spec.id)
            .map(|(t, r)| (t, *r))
            .collect();
        let foreign: Vec<_> = plan.foreign.iter().filter(|t| t.spec == spec.id).collect();
        lines.extend(table::process_lines(i, spec, &mine, &foreign));
    }

    // 2. Allow-listed services: one elevated helper for all of them.
    if !plan.elevate_ids.is_empty() {
        let labels = plan
            .elevate_ids
            .iter()
            .filter_map(|id| table::spec(id))
            .map(|s| s.service_label)
            .collect::<Vec<_>>()
            .join(" and ");
        let first = index(plan.elevate_ids[0]);
        let outcome = match std::env::current_exe() {
            Ok(exe) => win::run_elevated(
                exe.as_os_str(),
                &table::stop_services_params(&plan.elevate_ids),
                ELEVATED_TIMEOUT,
            ),
            Err(e) => Err(win::ElevateError::Failed(e.to_string())),
        };
        match outcome {
            Err(win::ElevateError::Declined) => lines.push(Line {
                spec: first,
                text: format!("Administrator approval was declined, so the {labels} kept running."),
                error: true,
            }),
            Err(win::ElevateError::Failed(why)) => lines.push(Line {
                spec: first,
                text: format!("Could not stop the {labels}: {why}."),
                error: true,
            }),
            Ok(code) => {
                // Report from the services' real state, not just the exit code.
                let after = win::service_states(&plan.services);
                for id in &plan.elevate_ids {
                    let Some(spec) = table::spec(id) else {
                        continue;
                    };
                    let still: Vec<&str> = after
                        .iter()
                        .filter(|s| s.running && spec.services.contains(&s.name))
                        .map(|s| s.name)
                        .collect();
                    lines.push(table::service_line(index(id), spec, code, &still));
                }
            }
        }
    }
    table::finish(lines)
}

/// Entry point for the elevated `--stop-services <ids...>` invocation. Returns the exit code.
pub fn stop_services_elevated(ids: &[String]) -> i32 {
    let services = table::services_for_ids(ids);
    let stopped = if services.is_empty() {
        0
    } else {
        win::stop_services(&services, SERVICE_STOP_TIMEOUT)
    };
    table::stop_exit_code(stopped, services.len())
}

fn studio_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Cannot locate OpenChroma: {e}"))?;
    exe.parent()
        .map(PathBuf::from)
        .ok_or_else(|| "Cannot locate the OpenChroma folder.".into())
}

fn engine_path() -> Result<PathBuf, String> {
    Ok(studio_dir()?.join(ENGINE_EXE))
}

fn run_value_enabled(name: &str) -> bool {
    win::read_run_value(name)
        .as_deref()
        .and_then(table::parse_run_value)
        .is_some_and(|p| p.is_file())
}

fn set_run_value(name: &str, target: Option<&OsStr>) -> Result<(), String> {
    match target {
        Some(exe) => win::write_run_value(name, &table::quote_run_value(exe)),
        None => win::delete_run_value(name),
    }
}

fn task_exists() -> bool {
    task::exists(TASK_NAME)
}

/// Whether the engine starts at sign-in: the admin scheduled task, or the older
/// per-user Run value. Runs a COM query: call it off the UI thread.
pub fn autostart_enabled() -> bool {
    task_exists() || run_value_enabled(RUN_VALUE)
}

/// `USERDOMAIN\USERNAME` of the signed-in user, read by the (non-elevated) studio and
/// handed to the elevated helper, whose environment may belong to another admin account.
fn signed_in_user() -> Result<String, String> {
    match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
        (Ok(d), Ok(u)) if table::plain_arg(&d) && table::plain_arg(&u) => Ok(format!("{d}\\{u}")),
        _ => Err("Cannot read the signed-in user's name.".into()),
    }
}

/// `--home "<dir>"`, so elevated helpers use the studio's state folder even where only
/// admins can write next to the program.
fn home_arg() -> Result<String, String> {
    let home = chroma_core::home().display().to_string();
    if table::plain_arg(&home) {
        Ok(format!("--home \"{home}\""))
    } else {
        Err("The settings folder path cannot be passed to the elevated helper (quote or trailing backslash).".into())
    }
}

/// On: registers the admin sign-in task (one UAC prompt) so memory lighting works, and
/// drops the old Run value. Off: removes both. May wait on a UAC prompt: call it off the
/// UI thread.
/// The agent next to the studio.
fn agent_path() -> Result<std::path::PathBuf, String> {
    std::env::current_exe()
        .map(|p| p.with_file_name(AGENT_EXE))
        .map_err(|e| format!("Cannot locate OpenChroma: {e}"))
}

/// Starts the tray agent (unprivileged, like the studio) unless it already runs.
pub fn start_agent() -> Result<(), String> {
    if chroma_core::ipc::agent_running() {
        return Ok(());
    }
    let agent = agent_path()?;
    if !agent.is_file() {
        return Err(format!("{AGENT_EXE} was not found next to OpenChroma."));
    }
    Command::new(&agent)
        .arg("--home")
        .arg(chroma_core::home())
        .current_dir(agent.parent().unwrap_or(&agent))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| format!("Couldn't start the tray agent: {e}"))
}

/// Writes or removes the tray agent's sign-in entry (no elevation needed).
fn set_tray_autostart(on: bool) -> Result<(), String> {
    if !on {
        return win::delete_run_value(TRAY_RUN_VALUE);
    }
    let agent = agent_path()?;
    let home = chroma_core::home().display().to_string();
    if !agent.is_file() || !table::plain_arg(&home) {
        return Ok(());
    }
    let mut line = table::quote_run_value(agent.as_os_str());
    line.push(format!(" --home \"{home}\""));
    win::write_run_value(TRAY_RUN_VALUE, &line)
}

pub fn set_autostart(on: bool) -> Result<(), String> {
    let studio = std::env::current_exe().map_err(|e| format!("Cannot locate OpenChroma: {e}"))?;
    set_tray_autostart(on)?;
    if !on {
        set_run_value(RUN_VALUE, None)?;
        if task_exists() {
            elevated(&studio, "--remove-task", "remove the start-up task")?;
        }
        return Ok(());
    }
    let engine = engine_path()?;
    if !engine.is_file() {
        return Err(format!(
            "{ENGINE_EXE} was not found next to OpenChroma ({}).",
            engine.display()
        ));
    }
    let params = format!("{} --install-task \"{}\"", home_arg()?, signed_in_user()?);
    elevated(&studio, &params, "create the start-up task")?;
    set_run_value(RUN_VALUE, None)
}

fn elevated(studio: &std::path::Path, params: &str, what: &str) -> Result<(), String> {
    match win::run_elevated(studio.as_os_str(), params, ELEVATED_TIMEOUT) {
        Ok(0) => Ok(()),
        Ok(code) => Err(format!("Couldn't {what} (code {code}).")),
        Err(win::ElevateError::Declined) => Err(format!(
            "Administrator approval was declined, so OpenChroma couldn't {what}."
        )),
        Err(win::ElevateError::Failed(e)) => Err(format!("Couldn't {what}: {e}")),
    }
}

/// Elevated `--install-task <DOMAIN\user>`: registers the sign-in task for the engine
/// next to this exe, passing it the state folder.
pub fn install_task_elevated(user: &str) -> i32 {
    let Ok(engine) = engine_path() else { return 1 };
    let home = chroma_core::home().display().to_string();
    if !table::plain_arg(user) || !user.contains('\\') || !table::plain_arg(&home) {
        return 1;
    }
    let dir = engine
        .parent()
        .map(|d| d.display().to_string())
        .unwrap_or_default();
    let args = format!("--home \"{home}\"");
    let xml = table::task_xml(user, &engine.display().to_string(), &args, &dir);
    i32::from(task::register(TASK_NAME, &xml).is_err())
}

/// Elevated `--remove-task`.
pub fn remove_task_elevated() -> i32 {
    i32::from(task::delete(TASK_NAME).is_err())
}

// ---------------------------------------------------------------------------------------------
// Keeping vendor lighting services off across restarts (opt-in, with restore)

type Record = std::collections::BTreeMap<String, u32>;

fn record_path() -> PathBuf {
    chroma_core::home().join(KEPT_OFF_FILE)
}

/// The recorded start types. A missing file is an empty record; an unreadable or
/// corrupt one is an error, so it is never silently overwritten.
fn kept_off_record() -> Result<Record, String> {
    match std::fs::read(record_path()) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|e| format!("{KEPT_OFF_FILE} is damaged ({e}); it was left as it is")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Record::new()),
        Err(e) => Err(format!("{KEPT_OFF_FILE}: {e}")),
    }
}

/// Writes the record through a temporary file and a rename, so a reader never sees a
/// half-written file and a crash leaves the old or the new record, never neither.
fn save_kept_off(record: &Record) -> Result<(), String> {
    let path = record_path();
    if record.is_empty() {
        return match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    }
    let bytes = serde_json::to_vec_pretty(record).map_err(|e| e.to_string())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// Services OpenChroma turned off that are still disabled, grouped by vendor.
pub fn kept_off() -> Vec<KeptOff> {
    let mut out: Vec<KeptOff> = Vec::new();
    for name in kept_off_record().unwrap_or_default().keys() {
        let Some(&svc) = table::ALLOWED_SERVICES
            .iter()
            .find(|s| **s == name.as_str())
        else {
            continue;
        };
        if win::service_start_type(svc) != Some(SERVICE_DISABLED) {
            continue;
        }
        let Some(spec) = table::spec_for_service(svc) else {
            continue;
        };
        match out.iter_mut().find(|k| k.id == spec.id) {
            Some(k) => k.services.push(svc),
            None => out.push(KeptOff {
                id: spec.id,
                name: spec.name,
                services: vec![svc],
            }),
        }
    }
    out
}

fn ids_arg(ids: &[&str]) -> Result<String, String> {
    let known: Vec<&str> = table::specs_for(ids).iter().map(|s| s.id).collect();
    if known.is_empty() {
        return Err("Nothing to change.".into());
    }
    Ok(known.join(" "))
}

/// Disables the vendors' lighting services and stops them (one UAC prompt). Their
/// previous start types are recorded for [`restore_services`].
pub fn keep_off(ids: &[&str]) -> Result<String, String> {
    let studio = std::env::current_exe().map_err(|e| format!("Cannot locate OpenChroma: {e}"))?;
    let params = format!("{} --disable-services {}", home_arg()?, ids_arg(ids)?);
    elevated(&studio, &params, "turn the service off")?;
    let names: Vec<&str> = table::specs_for(ids).iter().map(|s| s.short).collect();
    Ok(format!(
        "{} stays off, also after a restart. Use Restore to undo.",
        names.join(", ")
    ))
}

/// Puts the vendors' services back to their recorded start type and starts them.
pub fn restore_services(ids: &[&str]) -> Result<String, String> {
    let studio = std::env::current_exe().map_err(|e| format!("Cannot locate OpenChroma: {e}"))?;
    let params = format!("{} --restore-services {}", home_arg()?, ids_arg(ids)?);
    elevated(&studio, &params, "restore the service")?;
    let names: Vec<&str> = table::specs_for(ids).iter().map(|s| s.short).collect();
    Ok(format!("Restored {}.", names.join(", ")))
}

/// Elevated `--disable-services <ids>`. Each service's previous start type is saved
/// before it is changed; services that are not installed are skipped.
pub fn disable_services_elevated(ids: &[String]) -> i32 {
    let Ok(mut record) = kept_off_record() else {
        return 1;
    };
    // Entries for services that are no longer disabled are stale (changed back by hand).
    record.retain(|svc, _| win::service_start_type(svc) == Some(SERVICE_DISABLED));
    let mut failed = false;
    for svc in table::services_for_ids(ids) {
        let Some(previous) = win::service_start_type(svc) else {
            continue; // not installed
        };
        if previous == SERVICE_DISABLED {
            continue; // already off; not ours to restore
        }
        // Not disabled now, so its current start type is what Restore must bring back.
        record.insert(svc.to_string(), previous);
        if save_kept_off(&record).is_err() {
            // Without a record there is no way back, so change nothing.
            record.remove(svc);
            failed = true;
            continue;
        }
        if win::set_service_start_type(svc, SERVICE_DISABLED).is_err() {
            record.remove(svc);
            let _ = save_kept_off(&record);
            failed = true;
            continue;
        }
        let _ = win::stop_one(svc, SERVICE_STOP_TIMEOUT);
    }
    i32::from(failed)
}

/// Elevated `--restore-services <ids>`. Only services OpenChroma recorded are touched.
pub fn restore_services_elevated(ids: &[String]) -> i32 {
    let Ok(mut record) = kept_off_record() else {
        return 1;
    };
    let mut failed = false;
    for svc in table::services_for_ids(ids) {
        let Some(&start) = record.get(svc) else {
            continue;
        };
        if win::set_service_start_type(svc, start).is_err() {
            failed = true;
            continue;
        }
        record.remove(svc);
        if save_kept_off(&record).is_err() {
            failed = true;
        }
        if start == SERVICE_AUTO_START {
            let _ = win::start_service(svc);
        }
    }
    i32::from(failed)
}

/// Starts the engine if it is not running: through the admin sign-in task when it is
/// registered (memory lighting needs admin rights), otherwise `openchroma-engine.exe`
/// from the studio's folder. Waits up to a few seconds: call it off the UI thread.
pub fn launch_engine() -> Result<(), String> {
    if chroma_core::ipc::engine_running() {
        return Ok(());
    }
    if task::run(TASK_NAME) {
        let deadline = Instant::now() + ENGINE_START_TIMEOUT * 2;
        while Instant::now() < deadline {
            if chroma_core::ipc::engine_running() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let engine = engine_path()?;
    if !engine.is_file() {
        return Err(format!(
            "{ENGINE_EXE} was not found next to OpenChroma ({}).",
            engine.display()
        ));
    }
    let spawn = |flags: u32| {
        Command::new(&engine)
            .current_dir(engine.parent().unwrap_or(&engine))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    let base = CREATE_NO_WINDOW | DETACHED_PROCESS;
    let access_denied = windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED as i32;
    let mut child = match spawn(base | CREATE_BREAKAWAY_FROM_JOB) {
        Err(e) if e.raw_os_error() == Some(access_denied) => spawn(base),
        other => other,
    }
    .map_err(|e| format!("Could not start the engine: {e}"))?;

    let deadline = Instant::now() + ENGINE_START_TIMEOUT;
    loop {
        if chroma_core::ipc::engine_running() {
            return Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            // Another instance may have won the race in the meantime.
            if chroma_core::ipc::engine_running() {
                return Ok(());
            }
            return Err(format!(
                "The engine exited right after starting ({status})."
            ));
        }
        if Instant::now() >= deadline {
            return Err("The engine did not start within 2 s.".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Opens an `https://` page in the default browser (community submissions). Anything
/// else is ignored.
pub fn open_web_page(url: &str) {
    if url.len() > 8 && url[..8].eq_ignore_ascii_case("https://") {
        win::shell_open(url);
    }
}

/// Opens Windows Settings > Personalization > Dynamic Lighting.
pub fn open_dynamic_lighting_settings() {
    win::shell_open("ms-settings:personalization-lighting");
}

#[cfg(test)]
mod live_tests {
    //! Run with `cargo test -p chroma-studio -- --ignored --nocapture`. Read-only except the
    //! autostart test, which writes and deletes its own uniquely named test value.
    use super::*;

    #[test]
    #[ignore = "reads the live system"]
    fn live_conflicts_snapshot() {
        let _ = conflicts(); // warm up (DLL loads, SID lookup)
        let t = Instant::now();
        let list = conflicts();
        let took = t.elapsed();
        for c in &list {
            println!(
                "{:<10} running={:<3} needs_admin={:<5} {} | affects: {} | loses: {}",
                c.id, c.running, c.needs_admin, c.name, c.affects, c.loses
            );
        }
        println!("conflicts() took {took:?}");
        let procs = win::processes(true);
        for p in &procs {
            println!("  process {:>6} {:<36} mine={}", p.pid, p.name, p.mine);
        }
        for s in win::service_states(&table::all_services()) {
            println!(
                "  service {:<26} running={} pid={}",
                s.name, s.running, s.pid
            );
        }
    }

    struct Cleanup(String);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = set_run_value(&self.0, None);
        }
    }

    #[test]
    #[ignore = "writes and removes a test value under HKCU Run"]
    fn live_autostart_round_trip() {
        let name = format!("OpenChroma-SelfTest-{}", std::process::id());
        let _cleanup = Cleanup(name.clone());
        assert!(!run_value_enabled(&name));

        let exe = std::env::current_exe().unwrap();
        set_run_value(&name, Some(exe.as_os_str())).unwrap();
        assert_eq!(
            win::read_run_value(&name).unwrap(),
            format!("\"{}\"", exe.display())
        );
        assert!(run_value_enabled(&name));

        // Pointing at a missing file reads as disabled.
        let missing = exe.with_file_name("openchroma-does-not-exist.exe");
        set_run_value(&name, Some(missing.as_os_str())).unwrap();
        assert!(!run_value_enabled(&name));

        set_run_value(&name, None).unwrap();
        assert!(win::read_run_value(&name).is_none());
        assert!(!run_value_enabled(&name));
        // Deleting twice is fine.
        set_run_value(&name, None).unwrap();
        // The real value is only read, never written, here.
        println!("real OpenChroma autostart enabled: {}", autostart_enabled());
    }
}
