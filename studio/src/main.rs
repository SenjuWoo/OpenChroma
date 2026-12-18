//! OpenChroma native desktop editor.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod app;
#[cfg(test)]
mod app_icon;
mod community;
mod components_ui;
mod demo;
mod desk;
mod drawers;
mod editor;
mod geometry;
mod gradient_ui;
mod inspector;
mod library;
mod live;
mod overlays_ui;
mod persist;
mod settings;
mod system;
mod widgets;

use chroma_core::{bus::Instance, ipc::ROLE_STUDIO, profiles};
use eframe::egui;

const TITLE: &str = "OpenChroma";

/// Brings the already open studio window to the front.
fn focus_existing() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    let title: Vec<u16> = TITLE.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `title` is a valid NUL-terminated UTF-16 string for the duration of the call.
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title.as_ptr());
        if !hwnd.is_null() {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Elevated helpers get the studio's state folder, so their records land where the
    // studio reads them.
    let mut args = args;
    if let Some(at) = args.iter().position(|a| a == "--home") {
        if let Some(dir) = args.get(at + 1)
            && !chroma_core::set_home(dir.into())
        {
            std::process::exit(1);
        }
        args.drain(at..(at + 2).min(args.len()));
    }
    let flag = |name: &str| args.iter().any(|a| a == name);
    if flag("--install-elevated") {
        std::process::exit(system::install_elevated_main(&args));
    }
    if flag("--install") {
        std::process::exit(system::install_main(&args));
    }
    if flag("--uninstall-elevated") {
        std::process::exit(system::uninstall_elevated_main(&args));
    }
    if flag("--uninstall") {
        std::process::exit(system::uninstall_main(&args));
    }
    if let Some(at) = args.iter().position(|a| a == "--stop-services") {
        std::process::exit(system::stop_services_elevated(&args[at + 1..]));
    }
    if let Some(at) = args.iter().position(|a| a == "--disable-services") {
        std::process::exit(system::disable_services_elevated(&args[at + 1..]));
    }
    if let Some(at) = args.iter().position(|a| a == "--restore-services") {
        std::process::exit(system::restore_services_elevated(&args[at + 1..]));
    }
    if let Some(at) = args.iter().position(|a| a == "--install-task") {
        let user = args.get(at + 1).map(String::as_str).unwrap_or_default();
        std::process::exit(system::install_task_elevated(user));
    }
    if args.iter().any(|a| a == "--remove-task") {
        std::process::exit(system::remove_task_elevated());
    }
    // From the tray: start the engine (sign-in task or spawn) without opening a window.
    if args.iter().any(|a| a == "--start-engine") {
        std::process::exit(i32::from(system::launch_engine().is_err()));
    }
    let demo = args.iter().any(|a| a == "--demo");
    // Demo mode never takes the studio role, so it can run beside a real studio.
    let _instance = if demo {
        None
    } else {
        match Instance::acquire(ROLE_STUDIO) {
            Ok(instance) => Some(instance),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                focus_existing();
                return;
            }
            Err(_) => None,
        }
    };
    if !demo {
        // Sign-in entries written by older versions (off the UI thread: COM and registry).
        let _ = std::thread::Builder::new()
            .name("repair-autostart".into())
            .spawn(system::repair_autostart);
    }
    let icon = egui::IconData {
        rgba: desk::icon_rgba(64),
        width: 64,
        height: 64,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(TITLE)
            .with_inner_size([1360.0, 820.0])
            .with_min_inner_size([1100.0, 700.0])
            .with_icon(icon),
        centered: true,
        ..Default::default()
    };
    let _ = eframe::run_native(
        TITLE,
        options,
        Box::new(move |cc| {
            desk::install_fonts(&cc.egui_ctx);
            desk::configure(&cc.egui_ctx);
            Ok(Box::new(app::Studio::new(cc, demo, &args)))
        }),
    );
    // Closing the window ends the studio; background pollers end with the process.
    std::process::exit(0);
}
