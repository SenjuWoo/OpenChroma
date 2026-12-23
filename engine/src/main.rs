//! OpenChroma background engine.
//!
//! Usage:
//!   openchroma-engine                 run the lighting engine (normally started by the studio)
//!   openchroma-engine --dry-run       format packets but never send them (logs `DRY` lines)
//!   openchroma-engine --effect <name> force an effect (solid, breath, wave, spectrum, aurora, screen, off)
//!   openchroma-engine --stop          ask a running engine to exit
//!   openchroma-engine --probe         list devices and run read-only identification, then exit
//!   openchroma-engine --status        print the running engine's status (JSON)
//!   openchroma-engine --capture <n>   internal: screen capture helper for display n
//!   openchroma-engine --audio         internal: music (loopback) helper
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod audio;
mod capture;
mod devices;
mod inputs;
#[cfg(feature = "lamparray")]
mod lamp;
mod runtime;
mod sys;

use chroma_core::Effect;
use devices::IoMode;

fn parse_effect(name: &str) -> Option<Effect> {
    Effect::from_id(name)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
    };
    // The sign-in task passes the studio's state folder, so an elevated engine installed
    // where only admins can write still shares settings with the studio.
    if let Some(dir) = value("--home") {
        let _ = chroma_core::set_home(dir.into());
    }
    let mode = if flag("--dry-run") {
        IoMode::DryRun
    } else {
        IoMode::Hardware
    };

    if flag("--help") || flag("-h") || flag("--version") {
        sys::attach_console();
        println!("OpenChroma engine {}", env!("CARGO_PKG_VERSION"));
        println!(
            "  --probe | --status | --stop | --dry-run | --effect <name> | --home <dir> | --capture <display>"
        );
        return;
    }
    if flag("--audio") {
        std::process::exit(audio::run_helper());
    }
    if let Some(display) = value("--capture") {
        std::process::exit(capture::run_helper(display.parse().unwrap_or(0)));
    }
    if flag("--stop") {
        let _ = chroma_core::ipc::signal(chroma_core::ipc::EVENT_STOP);
        return;
    }
    if flag("--status") {
        sys::attach_console();
        std::process::exit(print_status());
    }
    if flag("--probe") {
        sys::attach_console();
        // Every HID LampArray (page 0x59) node, enumeration only (ADR-023).
        for line in devices::lamparray_nodes(devices::ScanOptions { experimental: true }) {
            println!("{line}");
        }
        std::process::exit(runtime::probe(mode));
    }
    let effect = value("--effect").and_then(|name| parse_effect(name));
    std::process::exit(runtime::run(runtime::Options { mode, effect }));
}

/// Prints the running engine's status: asks for a fresh one, and falls back to the last
/// one it published. Exit code 1 when no engine is running.
fn print_status() -> i32 {
    use chroma_core::{Status, ipc};
    if !ipc::engine_running() {
        eprintln!("no engine is running");
        return 1;
    }
    let mut scratch = Vec::new();
    let status = ipc::channel(ipc::STATUS).ok().and_then(|mut channel| {
        let mut latest = ipc::recv_json::<Status>(&mut channel, &mut scratch);
        let _ = ipc::signal(ipc::EVENT_WAKE);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if let Some(fresh) = ipc::recv_json::<Status>(&mut channel, &mut scratch) {
                latest = Some(fresh);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        latest
    });
    match status.and_then(|s| serde_json::to_string_pretty(&s).ok()) {
        Some(json) => {
            println!("{json}");
            0
        }
        None => {
            eprintln!("the engine did not answer");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn effect_names_parse_case_insensitively() {
        assert_eq!(
            super::parse_effect("screen"),
            Some(chroma_core::Effect::Screen)
        );
        assert_eq!(
            super::parse_effect("Breath"),
            Some(chroma_core::Effect::Breath)
        );
        assert_eq!(super::parse_effect("disco"), None);
    }
}
