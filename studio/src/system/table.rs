//! Pure logic behind `system`: the conflict table, matching, close planning, argument
//! building, Run-value quoting and report text. No Win32 calls here, so all of it is tested.

use super::Conflict;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// The only services the elevated `--stop-services` step may ever touch (ADR-009).
/// ASUS ArmouryCrateService, AsusFanControlService and LGHUBUpdaterService are deliberately
/// absent and must stay absent.
pub const ALLOWED_SERVICES: [&str; 4] = [
    "LightingService",
    "Razer Chroma SDK Server",
    "Razer Chroma SDK Service",
    "SignalRgb.Service",
];

/// One row of the conflict table.
#[derive(Debug)]
pub struct Spec {
    pub id: &'static str,
    pub name: &'static str,
    /// Short name for summaries ("Closed G HUB.").
    pub short: &'static str,
    /// Image names, compared case-insensitively; a trailing `*` makes it a prefix match.
    pub processes: &'static [&'static str],
    /// Service names (all of them are in [`ALLOWED_SERVICES`]).
    pub services: &'static [&'static str],
    /// How the services are named in summaries ("Stopped ASUS Aura lighting service.").
    pub service_label: &'static str,
    pub affects: &'static str,
    pub loses: &'static str,
}

pub const SPECS: &[Spec] = &[
    Spec {
        id: "lghub",
        name: "Logitech G HUB",
        short: "G HUB",
        processes: &[
            "lghub.exe",
            "lghub_agent.exe",
            "lghub_system_tray.exe",
            "lghub_gl.exe",
        ],
        services: &[],
        service_label: "",
        affects: "G560 speakers and Logitech gear",
        loses: "G HUB profiles, macros and per-game switching",
    },
    Spec {
        id: "razer",
        name: "Razer Synapse / Chroma",
        short: "Razer Synapse",
        processes: &["RazerAppEngine.exe", "RzSmartlightingDeviceManager.exe"],
        services: &["Razer Chroma SDK Server", "Razer Chroma SDK Service"],
        service_label: "Razer Chroma SDK services",
        affects: "Basilisk V3 and Razer gear",
        loses: "Synapse macros, Chroma integrations and software DPI stages",
    },
    Spec {
        id: "signalrgb",
        name: "SignalRGB",
        short: "SignalRGB",
        processes: &["SignalRgb*"],
        services: &["SignalRgb.Service"],
        service_label: "SignalRGB service",
        affects: "all RGB devices and a screen-capture slot",
        loses: "SignalRGB effects and layouts",
    },
    Spec {
        id: "aura",
        name: "ASUS Aura (Armoury Crate lighting)",
        short: "ASUS Aura",
        processes: &[],
        services: &["LightingService"],
        service_label: "ASUS Aura lighting service",
        affects: "Strix keyboard and motherboard RGB",
        loses: "Armoury Crate lighting effects (fans, power and other Armoury features keep running)",
    },
    Spec {
        id: "openrgb",
        name: "OpenRGB",
        short: "OpenRGB",
        processes: &["OpenRGB.exe"],
        services: &[],
        service_label: "",
        affects: "the RGB devices it is configured for",
        loses: "OpenRGB profiles and effects",
    },
    Spec {
        id: "icue",
        name: "Corsair iCUE",
        short: "iCUE",
        processes: &["iCUE.exe", "Corsair.Service.exe"],
        services: &[],
        service_label: "",
        affects: "Corsair gear",
        loses: "iCUE lighting, macros and fan curves set in iCUE",
    },
    Spec {
        id: "mystic",
        name: "MSI Mystic Light",
        short: "Mystic Light",
        processes: &["LEDKeeper2.exe", "MysticLight*.exe"],
        services: &[],
        service_label: "",
        affects: "MSI motherboard and graphics card RGB",
        loses: "Mystic Light effects",
    },
];

/// A process seen in the snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proc {
    pub pid: u32,
    /// Image name, e.g. "lghub_agent.exe".
    pub name: String,
    /// Owned by the current user and its token could be read. Only resolved when closing.
    pub mine: bool,
}

/// Status of one service from the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Svc {
    pub name: &'static str,
    /// SERVICE_RUNNING right now.
    pub running: bool,
    /// Host process id while running (0 otherwise).
    pub pid: u32,
}

pub fn spec(id: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.id == id)
}

/// Known specs for `ids`, in request order, without duplicates. Unknown ids are dropped.
pub fn specs_for<S: AsRef<str>>(ids: &[S]) -> Vec<&'static Spec> {
    let mut out: Vec<&'static Spec> = Vec::new();
    for id in ids {
        if let Some(s) = spec(id.as_ref())
            && !out.iter().any(|o| o.id == s.id)
        {
            out.push(s);
        }
    }
    out
}

/// Every service name the table mentions (for one SCM pass).
pub fn all_services() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for s in SPECS.iter().flat_map(|s| s.services.iter().copied()) {
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// Case-insensitive image-name match; one `*` in `pattern` matches any run of characters
/// ("SignalRgb*" = starts with, "MysticLight*.exe" = starts and ends with). Some protected
/// processes report their image without the extension (on this machine ToolHelp lists
/// "RzSmartlightingDeviceManager"), so a name with no extension at all is also tried against
/// the pattern without ".exe".
pub fn image_matches(pattern: &str, name: &str) -> bool {
    if glob_matches(pattern, name) {
        return true;
    }
    let has_exe = |s: &str| {
        s.len() >= 4
            && s.get(s.len() - 4..)
                .is_some_and(|e| e.eq_ignore_ascii_case(".exe"))
    };
    !name.is_empty()
        && !name.contains('.')
        && has_exe(pattern)
        && glob_matches(&pattern[..pattern.len() - 4], name)
}

fn glob_matches(pattern: &str, name: &str) -> bool {
    let Some((prefix, suffix)) = pattern.split_once('*') else {
        return name.eq_ignore_ascii_case(pattern);
    };
    if name.len() < prefix.len() + suffix.len() {
        return false;
    }
    let head = name.get(..prefix.len());
    let tail = name.get(name.len() - suffix.len()..);
    head.is_some_and(|h| h.eq_ignore_ascii_case(prefix))
        && tail.is_some_and(|t| t.eq_ignore_ascii_case(suffix))
}

/// The table row a process image belongs to, if any.
pub fn spec_for_process(name: &str) -> Option<&'static Spec> {
    SPECS
        .iter()
        .find(|s| s.processes.iter().any(|p| image_matches(p, name)))
}

fn spec_owns_process(spec: &Spec, name: &str) -> bool {
    spec.processes.iter().any(|p| image_matches(p, name))
}

/// Processes that host one of the running table services. They are counted (and stopped) as
/// the service, never as a user process.
fn service_hosts(svcs: &[Svc]) -> Vec<u32> {
    svcs.iter()
        .filter(|s| s.running && s.pid != 0)
        .map(|s| s.pid)
        .collect()
}

/// Builds the conflict list: one entry per table row with at least one matching process or
/// running service. `needs_admin` is true when any of its services is running.
pub fn match_conflicts(procs: &[Proc], svcs: &[Svc]) -> Vec<Conflict> {
    let hosts = service_hosts(svcs);
    SPECS
        .iter()
        .filter_map(|spec| {
            let processes = procs
                .iter()
                .filter(|p| !hosts.contains(&p.pid) && spec_owns_process(spec, &p.name))
                .count();
            let services = svcs
                .iter()
                .filter(|s| s.running && spec.services.contains(&s.name))
                .count();
            let running = processes + services;
            (running > 0).then_some(Conflict {
                id: spec.id,
                name: spec.name,
                affects: spec.affects,
                loses: spec.loses,
                running,
                needs_admin: services > 0,
                can_keep_off: services > 0,
            })
        })
        .collect()
}

/// A process the close step acts on or reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub spec: &'static str,
    pub pid: u32,
    pub name: String,
}

/// What `close_conflicts` will do.
#[derive(Debug, Default)]
pub struct ClosePlan {
    pub specs: Vec<&'static Spec>,
    /// User-level processes owned by the current user: WM_CLOSE, wait, terminate.
    pub close: Vec<Target>,
    /// Matching processes of other users, elevated or system processes: reported only.
    pub foreign: Vec<Target>,
    /// Running allow-listed services that need the elevated step.
    pub services: Vec<&'static str>,
    /// Ids to pass to `--stop-services` (those with a running allow-listed service).
    pub elevate_ids: Vec<&'static str>,
}

pub fn plan_close(specs: &[&'static Spec], procs: &[Proc], svcs: &[Svc]) -> ClosePlan {
    let hosts = service_hosts(svcs);
    let mut plan = ClosePlan {
        specs: specs.to_vec(),
        ..Default::default()
    };
    for spec in specs {
        for p in procs {
            if hosts.contains(&p.pid) || !spec_owns_process(spec, &p.name) {
                continue;
            }
            let t = Target {
                spec: spec.id,
                pid: p.pid,
                name: p.name.clone(),
            };
            if p.mine {
                plan.close.push(t);
            } else {
                plan.foreign.push(t);
            }
        }
        let mut any = false;
        for s in svcs {
            if s.running
                && spec.services.contains(&s.name)
                && ALLOWED_SERVICES.contains(&s.name)
                && !plan.services.contains(&s.name)
            {
                plan.services.push(s.name);
                any = true;
            }
        }
        if any {
            plan.elevate_ids.push(spec.id);
        }
    }
    plan
}

/// Maps `--stop-services` ids to allow-listed service names. Anything else is ignored.
pub fn services_for_ids<S: AsRef<str>>(ids: &[S]) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for spec in specs_for(ids) {
        for s in spec.services {
            if ALLOWED_SERVICES.contains(s) && !out.contains(s) {
                out.push(s);
            }
        }
    }
    out
}

/// The spec that owns an allow-listed service.
pub fn spec_for_service(name: &str) -> Option<&'static Spec> {
    SPECS.iter().find(|s| s.services.contains(&name))
}

/// True when `s` can sit inside double quotes on a command line unchanged: no quotes,
/// no control characters, no trailing backslash (which would escape the closing quote).
pub fn plain_arg(s: &str) -> bool {
    !s.is_empty() && !s.chars().any(|c| c == '"' || c.is_control()) && !s.ends_with('\\')
}

/// Scheduled-task definition that starts the engine with the user's highest rights at
/// sign-in: no time limit, runs on battery, one instance.
pub fn task_xml(user: &str, engine: &str, args: &str, dir: &str) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>Starts the OpenChroma lighting engine when you sign in.</Description></RegistrationInfo>
  <Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{user}</UserId></LogonTrigger></Triggers>
  <Principals><Principal id="Author"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>HighestAvailable</RunLevel></Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>4</Priority>
  </Settings>
  <Actions Context="Author"><Exec><Command>{engine}</Command><Arguments>{args}</Arguments><WorkingDirectory>{dir}</WorkingDirectory></Exec></Actions>
</Task>
"#,
        user = esc(user),
        engine = esc(engine),
        args = esc(args),
        dir = esc(dir),
    )
}

/// Exit code of the elevated step: 0 all stopped, 2 partial, 1 failure (or nothing valid).
pub fn stop_exit_code(stopped: usize, total: usize) -> i32 {
    match (stopped, total) {
        (_, 0) => 1,
        (s, t) if s >= t => 0,
        (0, _) => 1,
        _ => 2,
    }
}

/// Quotes one command-line argument the way `CommandLineToArgvW` / the MSVC runtime parse it.
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// Parameters for the elevated child: `--stop-services <id> <id>...`.
pub fn stop_services_params(ids: &[&str]) -> String {
    let mut out = String::from("--stop-services");
    for id in ids {
        out.push(' ');
        out.push_str(&quote_arg(id));
    }
    out
}

/// Run-key data for `exe`: the path in double quotes.
pub fn quote_run_value(exe: &OsStr) -> OsString {
    let mut out = OsString::with_capacity(exe.len() + 2);
    out.push("\"");
    out.push(exe);
    out.push("\"");
    out
}

/// The executable path in a Run-key command line: the quoted part, or for an unquoted value
/// everything up to and including the first ".exe" (else the whole trimmed value).
pub fn parse_run_value(value: &str) -> Option<PathBuf> {
    let v = value.trim();
    let path = if let Some(rest) = v.strip_prefix('"') {
        match rest.find('"') {
            Some(end) => &rest[..end],
            None => rest,
        }
    } else {
        let lower = v.to_ascii_lowercase();
        match lower.find(".exe") {
            Some(i) => &v[..i + 4],
            None => v,
        }
    };
    let path = path.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// Per-process result of the close step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcResult {
    /// Exited after WM_CLOSE.
    Closed,
    /// Terminated after the grace period.
    Terminated,
    /// Could not be opened for termination (Win32 error code).
    NotOpened(u32),
    /// Still running after TerminateProcess (Win32 error code, 0 if it just did not exit).
    Survived(u32),
}

/// One summary sentence; `error` lines turn the whole result into `Err`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub spec: usize,
    pub text: String,
    pub error: bool,
}

fn unique_names<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let mut seen: Vec<&str> = Vec::new();
    for n in names {
        if !seen.iter().any(|s| s.eq_ignore_ascii_case(n)) {
            seen.push(n);
        }
    }
    seen.join(", ")
}

/// Sentences for the user-level part of one conflict.
pub fn process_lines(
    spec_index: usize,
    spec: &Spec,
    results: &[(&Target, ProcResult)],
    foreign: &[&Target],
) -> Vec<Line> {
    let mut lines = Vec::new();
    let ended = results
        .iter()
        .filter(|(_, r)| matches!(r, ProcResult::Closed | ProcResult::Terminated))
        .count();
    let failed: Vec<&str> = results
        .iter()
        .filter(|(_, r)| matches!(r, ProcResult::NotOpened(_) | ProcResult::Survived(_)))
        .map(|(t, _)| t.name.as_str())
        .collect();
    if ended > 0 && failed.is_empty() {
        lines.push(Line {
            spec: spec_index,
            text: format!("Closed {}.", spec.short),
            error: false,
        });
    }
    if !failed.is_empty() {
        lines.push(Line {
            spec: spec_index,
            text: format!(
                "Could not close {} ({} kept running).",
                spec.short,
                unique_names(failed)
            ),
            error: true,
        });
    }
    if !foreign.is_empty() {
        lines.push(Line {
            spec: spec_index,
            text: format!(
                "Left {} running: it belongs to the system, another user or runs as administrator.",
                unique_names(foreign.iter().map(|t| t.name.as_str()))
            ),
            error: false,
        });
    }
    lines
}

/// Sentence for the service part of one conflict, given which of its services still run.
pub fn service_line(spec_index: usize, spec: &Spec, exit_code: i32, still: &[&str]) -> Line {
    if still.is_empty() {
        Line {
            spec: spec_index,
            text: format!("Stopped {}.", spec.service_label),
            error: false,
        }
    } else if exit_code == 0 {
        Line {
            spec: spec_index,
            text: format!(
                "{} stopped but started again ({}).",
                spec.service_label,
                still.join(", ")
            ),
            error: true,
        }
    } else {
        Line {
            spec: spec_index,
            text: format!(
                "Could not stop {} ({}).",
                spec.service_label,
                still.join(", ")
            ),
            error: true,
        }
    }
}

/// Joins the sentences (grouped per conflict, in request order) into the final result.
pub fn finish(mut lines: Vec<Line>) -> Result<String, String> {
    if lines.is_empty() {
        return Ok("Nothing to close: none of the selected programs is running.".into());
    }
    lines.sort_by_key(|l| l.spec);
    let text = lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    if lines.iter().any(|l| l.error) {
        Err(text)
    } else {
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, name: &str, mine: bool) -> Proc {
        Proc {
            pid,
            name: name.into(),
            mine,
        }
    }

    fn svc(name: &'static str, running: bool, pid: u32) -> Svc {
        Svc { name, running, pid }
    }

    fn ids(c: &[Conflict]) -> Vec<&'static str> {
        c.iter().map(|c| c.id).collect()
    }

    #[test]
    fn table_is_consistent() {
        let mut seen = Vec::new();
        for s in SPECS {
            assert!(!seen.contains(&s.id), "duplicate id {}", s.id);
            seen.push(s.id);
            for svc in s.services {
                assert!(ALLOWED_SERVICES.contains(svc), "{svc} not allow-listed");
            }
            assert_eq!(
                s.services.is_empty(),
                s.service_label.is_empty(),
                "{}",
                s.id
            );
            assert!(
                !s.processes.is_empty() || !s.services.is_empty(),
                "{}",
                s.id
            );
        }
        for svc in ALLOWED_SERVICES {
            assert!(SPECS.iter().any(|s| s.services.contains(&svc)));
        }
    }

    #[test]
    fn protected_services_are_never_allow_listed() {
        for name in [
            "ArmouryCrateService",
            "ArmouryCrate.Service",
            "AsusFanControlService",
            "AsusCertService",
            "LGHUBUpdaterService",
            "Razer Elevation Service",
        ] {
            assert!(!ALLOWED_SERVICES.contains(&name));
            assert!(!all_services().contains(&name));
        }
        assert!(services_for_ids(&["lghub"]).is_empty());
    }

    #[test]
    fn image_matching_is_case_insensitive_and_supports_prefixes() {
        assert!(image_matches("lghub_agent.exe", "LGHUB_AGENT.EXE"));
        assert!(!image_matches("lghub.exe", "lghub_agent.exe"));
        assert!(!image_matches("lghub.exe", "lghub.exe.bak"));
        assert!(image_matches("SignalRgb*", "signalrgb.exe"));
        assert!(image_matches("SignalRgb*", "SignalRgbService.exe"));
        assert!(!image_matches("SignalRgb*", "Signal.exe"));
        assert!(!image_matches("SignalRgb*", "xSignalRgb.exe"));
        assert!(image_matches("MysticLight*.exe", "MysticLight3.exe"));
        assert!(image_matches("MysticLight*.exe", "mysticlight.EXE"));
        assert!(!image_matches("MysticLight*.exe", "MysticLight3.dll"));
        assert!(!image_matches("MysticLight*.exe", "MysticLigh.exe"));
        // Extension-less image names (protected processes).
        assert!(image_matches(
            "RzSmartlightingDeviceManager.exe",
            "RzSmartlightingDeviceManager"
        ));
        assert!(image_matches("MysticLight*.exe", "MysticLight3"));
        assert!(!image_matches("lghub.exe", "lghub_agent"));
        assert!(!image_matches("lghub.exe", ".exe"));
        assert!(!image_matches("OpenRGB.exe", "OpenRGB.dll"));
        // non-ASCII names must not panic on a char boundary
        assert!(!image_matches("SignalRgb*", "Signalé€€€.exe"));
        assert_eq!(
            spec_for_process("RZSMARTLIGHTINGDEVICEMANAGER.exe")
                .unwrap()
                .id,
            "razer"
        );
        assert_eq!(spec_for_process("Corsair.Service.exe").unwrap().id, "icue");
        assert_eq!(spec_for_process("LEDKeeper2.exe").unwrap().id, "mystic");
        assert!(spec_for_process("RazerExperienceService.exe").is_none());
        assert!(spec_for_process("lghub_updater.exe").is_none());
        assert!(spec_for_process("ArmouryCrate.Service.exe").is_none());
    }

    #[test]
    fn nothing_running_means_no_conflicts() {
        assert!(match_conflicts(&[], &[]).is_empty());
        let svcs = [
            svc("LightingService", false, 0),
            svc("SignalRgb.Service", false, 0),
        ];
        assert!(match_conflicts(&[p(1, "explorer.exe", true)], &svcs).is_empty());
    }

    #[test]
    fn matches_this_machine_and_skips_service_hosts() {
        let procs = [
            p(30552, "lghub_agent.exe", true),
            p(30040, "lghub_system_tray.exe", true),
            p(4896, "lghub_updater.exe", false),
            p(2480, "RazerAppEngine.exe", true),
            p(6888, "RazerAppEngine.exe", true),
            p(7056, "RzSmartlightingDeviceManager", false),
            p(24428, "SignalRgbService.exe", false),
        ];
        let svcs = [
            svc("LightingService", true, 4872),
            svc("Razer Chroma SDK Server", true, 4848),
            svc("Razer Chroma SDK Service", true, 4824),
            svc("SignalRgb.Service", true, 24428),
        ];
        let c = match_conflicts(&procs, &svcs);
        assert_eq!(ids(&c), ["lghub", "razer", "signalrgb", "aura"]);
        let by = |id: &str| c.iter().find(|c| c.id == id).unwrap().clone();
        assert_eq!(by("lghub").running, 2);
        assert!(!by("lghub").needs_admin);
        assert_eq!(by("razer").running, 3 + 2);
        assert!(by("razer").needs_admin);
        // SignalRgbService.exe hosts the running service: counted once, as the service.
        assert_eq!(by("signalrgb").running, 1);
        assert!(by("signalrgb").needs_admin);
        assert_eq!(by("aura").running, 1);
        assert!(by("aura").needs_admin);
        assert_eq!(by("aura").name, "ASUS Aura (Armoury Crate lighting)");
        assert_eq!(by("lghub").affects, "G560 speakers and Logitech gear");
    }

    #[test]
    fn user_level_signalrgb_service_exe_counts_as_a_process() {
        let procs = [
            p(10, "SignalRgbService.exe", true),
            p(11, "SignalRgb.exe", true),
        ];
        let svcs = [svc("SignalRgb.Service", false, 0)];
        let c = match_conflicts(&procs, &svcs);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].running, 2);
        assert!(!c[0].needs_admin);
    }

    #[test]
    fn other_machines_are_detected() {
        let procs = [
            p(1, "OpenRGB.exe", true),
            p(2, "iCUE.exe", true),
            p(3, "MysticLight3.exe", true),
        ];
        assert_eq!(
            ids(&match_conflicts(&procs, &[])),
            ["openrgb", "icue", "mystic"]
        );
    }

    #[test]
    fn specs_for_dedups_and_drops_unknown_ids() {
        let s = specs_for(&["razer", "nope", "aura", "razer", "ArmouryCrateService"]);
        let got: Vec<_> = s.iter().map(|s| s.id).collect();
        assert_eq!(got, ["razer", "aura"]);
    }

    #[test]
    fn services_for_ids_maps_only_the_allow_list() {
        assert_eq!(
            services_for_ids(&["aura".to_string(), "razer".into(), "aura".into()]),
            [
                "LightingService",
                "Razer Chroma SDK Server",
                "Razer Chroma SDK Service"
            ]
        );
        assert_eq!(services_for_ids(&["signalrgb"]), ["SignalRgb.Service"]);
        assert!(services_for_ids(&["lghub", "openrgb", "icue", "mystic"]).is_empty());
        assert!(services_for_ids(&["LightingService", "ArmouryCrateService", ""]).is_empty());
        assert!(services_for_ids::<&str>(&[]).is_empty());
    }

    #[test]
    fn plan_splits_mine_foreign_and_services() {
        let procs = [
            p(30552, "lghub_agent.exe", true),
            p(2480, "RazerAppEngine.exe", true),
            p(7056, "RzSmartlightingDeviceManager", false),
            p(24428, "SignalRgbService.exe", false),
            p(99, "SignalRgb.exe", true),
        ];
        let svcs = [
            svc("LightingService", true, 4872),
            svc("Razer Chroma SDK Server", true, 4848),
            svc("Razer Chroma SDK Service", false, 0),
            svc("SignalRgb.Service", true, 24428),
        ];
        let plan = plan_close(&specs_for(&["razer", "signalrgb"]), &procs, &svcs);
        let pids = |v: &[Target]| v.iter().map(|t| t.pid).collect::<Vec<_>>();
        assert_eq!(pids(&plan.close), [2480, 99]);
        assert_eq!(pids(&plan.foreign), [7056]);
        assert_eq!(
            plan.services,
            ["Razer Chroma SDK Server", "SignalRgb.Service"]
        );
        assert_eq!(plan.elevate_ids, ["razer", "signalrgb"]);

        let plan = plan_close(&specs_for(&["lghub"]), &procs, &svcs);
        assert_eq!(pids(&plan.close), [30552]);
        assert!(plan.services.is_empty() && plan.elevate_ids.is_empty());

        let plan = plan_close(&specs_for(&["aura"]), &procs, &svcs);
        assert!(plan.close.is_empty() && plan.foreign.is_empty());
        assert_eq!(plan.services, ["LightingService"]);
        assert_eq!(plan.elevate_ids, ["aura"]);

        // A stopped service needs no elevation.
        let stopped = [svc("LightingService", false, 0)];
        assert!(
            plan_close(&specs_for(&["aura"]), &[], &stopped)
                .elevate_ids
                .is_empty()
        );
    }

    #[test]
    fn exit_codes() {
        assert_eq!(stop_exit_code(0, 0), 1);
        assert_eq!(stop_exit_code(3, 3), 0);
        assert_eq!(stop_exit_code(1, 3), 2);
        assert_eq!(stop_exit_code(0, 3), 1);
    }

    #[test]
    fn argument_quoting() {
        assert_eq!(quote_arg("aura"), "aura");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg("a b"), "\"a b\"");
        assert_eq!(quote_arg("a\"b"), "\"a\\\"b\"");
        assert_eq!(
            quote_arg("C:\\dir with space\\"),
            "\"C:\\dir with space\\\\\""
        );
        assert_eq!(quote_arg("a\\\\\"b"), "\"a\\\\\\\\\\\"b\"");
        assert_eq!(quote_arg("C:\\x\\y"), "C:\\x\\y");
    }

    #[test]
    fn stop_services_command_line() {
        assert_eq!(
            stop_services_params(&["aura", "razer"]),
            "--stop-services aura razer"
        );
        assert_eq!(stop_services_params(&[]), "--stop-services");
        assert_eq!(stop_services_params(&["a b"]), "--stop-services \"a b\"");
    }

    #[test]
    fn run_value_round_trip() {
        let exe = r"C:\Program Files\OpenChroma\openchroma-engine.exe";
        let quoted = quote_run_value(OsStr::new(exe));
        assert_eq!(quoted, OsStr::new(&format!("\"{exe}\"")));
        assert_eq!(
            parse_run_value(quoted.to_str().unwrap()),
            Some(PathBuf::from(exe))
        );
    }

    #[test]
    fn run_value_parsing() {
        assert_eq!(
            parse_run_value(r#"  "C:\a b\x.exe" --minimized"#),
            Some(PathBuf::from(r"C:\a b\x.exe"))
        );
        assert_eq!(
            parse_run_value(r#""C:\a b\x.exe"#),
            Some(PathBuf::from(r"C:\a b\x.exe"))
        );
        assert_eq!(
            parse_run_value(r"C:\a b\X.EXE --tray"),
            Some(PathBuf::from(r"C:\a b\X.EXE"))
        );
        assert_eq!(
            parse_run_value(r"C:\tools\thing"),
            Some(PathBuf::from(r"C:\tools\thing"))
        );
        assert_eq!(parse_run_value(""), None);
        assert_eq!(parse_run_value("   "), None);
        assert_eq!(parse_run_value("\"\""), None);
    }

    fn target(spec: &'static str, pid: u32, name: &str) -> Target {
        Target {
            spec,
            pid,
            name: name.into(),
        }
    }

    #[test]
    fn summaries() {
        let lghub = spec("lghub").unwrap();
        let razer = spec("razer").unwrap();
        let aura = spec("aura").unwrap();
        let a = target("lghub", 1, "lghub_agent.exe");
        let b = target("lghub", 2, "lghub_system_tray.exe");
        let lines = process_lines(
            0,
            lghub,
            &[(&a, ProcResult::Closed), (&b, ProcResult::Terminated)],
            &[],
        );
        let svc = service_line(1, aura, 0, &[]);
        let mut all = lines.clone();
        all.push(svc);
        assert_eq!(
            finish(all),
            Ok("Closed G HUB. Stopped ASUS Aura lighting service.".into())
        );

        let r = target("razer", 3, "RazerAppEngine.exe");
        let r2 = target("razer", 4, "RazerAppEngine.exe");
        let f = target("razer", 5, "RzSmartlightingDeviceManager");
        let lines = process_lines(
            0,
            razer,
            &[(&r, ProcResult::Closed), (&r2, ProcResult::Closed)],
            &[&f],
        );
        assert_eq!(
            finish(lines),
            Ok(
                "Closed Razer Synapse. Left RzSmartlightingDeviceManager running: it belongs \
                to the system, another user or runs as administrator."
                    .into()
            )
        );

        let lines = process_lines(
            0,
            razer,
            &[
                (&r, ProcResult::Survived(5)),
                (&r2, ProcResult::NotOpened(5)),
            ],
            &[],
        );
        assert_eq!(
            finish(lines),
            Err("Could not close Razer Synapse (RazerAppEngine.exe kept running).".into())
        );

        let line = service_line(2, razer, 2, &["Razer Chroma SDK Service"]);
        assert!(line.error);
        assert_eq!(
            line.text,
            "Could not stop Razer Chroma SDK services (Razer Chroma SDK Service)."
        );
        assert!(
            service_line(0, aura, 0, &["LightingService"])
                .text
                .contains("started again")
        );
        assert!(finish(Vec::new()).unwrap().starts_with("Nothing to close"));
    }

    #[test]
    fn summary_lines_are_grouped_by_conflict() {
        let lines = vec![
            Line {
                spec: 1,
                text: "B1.".into(),
                error: false,
            },
            Line {
                spec: 0,
                text: "A1.".into(),
                error: false,
            },
            Line {
                spec: 1,
                text: "B2.".into(),
                error: false,
            },
        ];
        assert_eq!(finish(lines), Ok("A1. B1. B2.".into()));
    }

    #[test]
    fn task_xml_escapes_and_never_times_out() {
        let xml = task_xml(
            "PC\\me",
            r"C:\A&B\openchroma-engine.exe",
            r#"--home "C:\A&B\state""#,
            r"C:\A&B",
        );
        assert!(xml.contains(r"<Command>C:\A&amp;B\openchroma-engine.exe</Command>"));
        assert!(xml.contains(r"<Arguments>--home &quot;C:\A&amp;B\state&quot;</Arguments>"));
        assert!(xml.contains("<RunLevel>HighestAvailable</RunLevel>"));
        assert!(xml.contains("<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"));
        assert!(xml.contains("<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>"));
    }

    #[test]
    fn plain_args_reject_quotes_and_trailing_backslashes() {
        assert!(plain_arg(r"D:\My apps\state"));
        assert!(plain_arg(r"PC\me"));
        assert!(!plain_arg(r#"C:\a"b"#));
        assert!(!plain_arg(r"C:\dir\"));
        assert!(!plain_arg(""));
    }

    #[test]
    fn keep_off_only_maps_to_allow_listed_services() {
        for svc in ALLOWED_SERVICES {
            assert!(spec_for_service(svc).is_some(), "{svc}");
        }
        assert!(spec_for_service("ArmouryCrateService").is_none());
        assert!(spec_for_service("AsusFanControlService").is_none());
    }
}
