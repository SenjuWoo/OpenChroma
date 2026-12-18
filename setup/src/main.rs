//! OpenChroma Setup: a single file that carries the program and installs it.
//!
//! Unpacks the program to a temporary folder and runs its own installer there
//! (`OpenChroma.exe --install`), which asks, installs to Program Files with one UAC
//! prompt, and opens OpenChroma. Options: `--quiet` (also `/S`), `--no-autostart`,
//! `--no-launch`.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod payload;

use std::path::Path;
use std::process::Command;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MessageBoxW,
};

static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));

/// Exit codes of `OpenChroma.exe --install`.
const DECLINED: i32 = 2;
const CANCELLED: i32 = 3;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn show(text: &str, error: bool) {
    let (text, title) = (wide(text), wide("OpenChroma Setup"));
    let icon = if error {
        MB_ICONERROR
    } else {
        MB_ICONINFORMATION
    };
    // SAFETY: NUL-terminated strings that outlive the call.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            text.as_ptr(),
            title.as_ptr(),
            MB_OK | icon | MB_SETFOREGROUND,
        )
    };
}

fn remove_dir(dir: &Path) {
    for _ in 0..20 {
        if std::fs::remove_dir_all(dir).is_ok() || !dir.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let quiet = args
        .iter()
        .any(|a| matches!(a.as_str(), "--quiet" | "/S" | "/s" | "/quiet" | "/silent"));
    let fail = |text: String| {
        if !quiet {
            show(&text, true);
        }
        1
    };
    let code = match payload::parse(PAYLOAD) {
        Ok(entries) if !entries.is_empty() => install(&entries, &args, quiet),
        Ok(_) => fail("This setup file has no program files. Download it again.".into()),
        Err(e) => fail(format!(
            "This setup file is damaged ({e}). Download it again."
        )),
    };
    std::process::exit(code);
}

fn install(entries: &[payload::Entry], args: &[String], quiet: bool) -> i32 {
    let dir = std::env::temp_dir().join(format!("OpenChroma-Setup-{}", std::process::id()));
    remove_dir(&dir);
    if let Err(e) = payload::extract(entries, &dir) {
        remove_dir(&dir);
        if !quiet {
            show(&format!("Couldn't unpack OpenChroma: {e}"), true);
        }
        return 1;
    }
    let report = dir.join("setup-report.txt");
    let mut cmd = Command::new(dir.join("OpenChroma.exe"));
    cmd.arg("--install").arg("--report").arg(&report);
    if quiet {
        cmd.arg("--quiet");
    }
    for pass in ["--no-autostart", "--no-launch"] {
        if args.iter().any(|a| a == pass) {
            cmd.arg(pass);
        }
    }
    let status = cmd.status();
    let message = std::fs::read_to_string(&report).unwrap_or_default();
    remove_dir(&dir);
    let code = match status {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            if !quiet {
                show(&format!("Couldn't start the installer: {e}"), true);
            }
            return 1;
        }
    };
    if !quiet && code != 0 && code != CANCELLED {
        let text = if message.trim().is_empty() {
            format!("OpenChroma wasn't installed (code {code}).")
        } else {
            message
        };
        show(&text, code != DECLINED);
    }
    code
}
