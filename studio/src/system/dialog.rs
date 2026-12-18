//! Native task dialogs for install and uninstall, which run without the studio window.

use super::win::wide;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::Foundation::{HWND, LPARAM, S_FALSE, S_OK, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    LoadIconWithScaleDown, TASKDIALOG_BUTTON, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0, TD_ERROR_ICON,
    TD_INFORMATION_ICON, TDCBF_CANCEL_BUTTON, TDCBF_CLOSE_BUTTON, TDF_ALLOW_DIALOG_CANCELLATION,
    TDF_CALLBACK_TIMER, TDF_SHOW_MARQUEE_PROGRESS_BAR, TDF_USE_HICON_MAIN,
    TDF_VERIFICATION_FLAG_CHECKED, TDM_CLICK_BUTTON, TDM_ENABLE_BUTTON,
    TDM_SET_PROGRESS_BAR_MARQUEE, TDN_BUTTON_CLICKED, TDN_CREATED, TDN_TIMER, TaskDialogIndirect,
};
use windows_sys::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForSystem, SetProcessDpiAwarenessContext,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{HICON, IDCANCEL, SendMessageW};

const TITLE: &str = "OpenChroma";
const ACTION: i32 = 100;

/// Sharp dialogs on scaled displays. Call once, before the first dialog.
pub fn dpi_aware() {
    // SAFETY: plain call; fails harmlessly when the awareness is already set.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
}

/// The app icon embedded in the executable (resource 1), at the dialog's icon size.
fn app_icon() -> HICON {
    let mut icon: HICON = null_mut();
    // SAFETY: valid module handle of this process and an out pointer.
    unsafe {
        let size = (32 * GetDpiForSystem() / 96) as i32;
        let module = GetModuleHandleW(null());
        if LoadIconWithScaleDown(module, 1 as _, size, size, &mut icon) < 0 {
            icon = null_mut();
        }
    }
    icon
}

fn config(main: &[u16], content: &[u16], title: &[u16]) -> TASKDIALOGCONFIG {
    let icon = app_icon();
    TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: if icon.is_null() {
            0
        } else {
            TDF_USE_HICON_MAIN
        },
        pszWindowTitle: title.as_ptr(),
        Anonymous1: TASKDIALOGCONFIG_0 { hMainIcon: icon },
        pszMainInstruction: main.as_ptr(),
        pszContent: content.as_ptr(),
        ..Default::default()
    }
}

/// Asks before acting. Returns `None` when cancelled, else the checkbox state (false
/// when there is no checkbox).
pub fn confirm(
    main: &str,
    content: &str,
    action: &str,
    check: Option<(&str, bool)>,
) -> Option<bool> {
    let (title, main, content) = (wide(TITLE), wide(main), wide(content));
    let action = wide(action);
    let check_text = check.map(|(t, _)| wide(t));
    let buttons = [TASKDIALOG_BUTTON {
        nButtonID: ACTION,
        pszButtonText: action.as_ptr(),
    }];
    let mut cfg = config(&main, &content, &title);
    cfg.dwFlags |= TDF_ALLOW_DIALOG_CANCELLATION;
    cfg.dwCommonButtons = TDCBF_CANCEL_BUTTON;
    cfg.cButtons = 1;
    cfg.pButtons = buttons.as_ptr();
    cfg.nDefaultButton = ACTION;
    if let Some(text) = &check_text {
        cfg.pszVerificationText = text.as_ptr();
        if check.is_some_and(|(_, on)| on) {
            cfg.dwFlags |= TDF_VERIFICATION_FLAG_CHECKED;
        }
    }
    let (mut button, mut checked) = (0i32, 0i32);
    // SAFETY: every pointer in `cfg` points at buffers that outlive the call.
    let hr = unsafe { TaskDialogIndirect(&cfg, &mut button, null_mut(), &mut checked) };
    (hr >= 0 && button == ACTION).then_some(checked != 0)
}

/// An information or error message with a Close button.
pub fn message(main: &str, content: &str, error: bool) {
    let (title, main, content) = (wide(TITLE), wide(main), wide(content));
    let mut cfg = config(&main, &content, &title);
    if error {
        cfg.dwFlags &= !TDF_USE_HICON_MAIN;
        cfg.Anonymous1 = TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_ERROR_ICON,
        };
    } else if cfg.dwFlags & TDF_USE_HICON_MAIN == 0 {
        cfg.Anonymous1 = TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_INFORMATION_ICON,
        };
    }
    cfg.dwFlags |= TDF_ALLOW_DIALOG_CANCELLATION;
    cfg.dwCommonButtons = TDCBF_CLOSE_BUTTON;
    // SAFETY: as in `confirm`.
    unsafe { TaskDialogIndirect(&cfg, null_mut(), null_mut(), null_mut()) };
}

static WORK_DONE: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn progress_events(
    hwnd: HWND,
    msg: u32,
    _: WPARAM,
    _: LPARAM,
    _: isize,
) -> i32 {
    let done = WORK_DONE.load(Ordering::Acquire);
    match msg as i32 {
        TDN_CREATED => unsafe {
            SendMessageW(hwnd, TDM_SET_PROGRESS_BAR_MARQUEE as u32, 1, 0);
            SendMessageW(hwnd, TDM_ENABLE_BUTTON as u32, IDCANCEL as usize, 0);
            S_OK
        },
        TDN_TIMER if done => unsafe {
            SendMessageW(hwnd, TDM_CLICK_BUTTON as u32, IDCANCEL as usize, 0);
            S_OK
        },
        // The work cannot be interrupted halfway: only the finished work closes it.
        TDN_BUTTON_CLICKED if !done => S_FALSE,
        _ => S_OK,
    }
}

/// Runs `work` on a worker thread behind a progress dialog that closes when it ends.
pub fn progress<T: Send>(main: &str, content: &str, work: impl FnOnce() -> T + Send) -> T {
    let (title, main, content) = (wide(TITLE), wide(main), wide(content));
    WORK_DONE.store(false, Ordering::Release);
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let out = work();
            WORK_DONE.store(true, Ordering::Release);
            out
        });
        let mut cfg = config(&main, &content, &title);
        cfg.dwFlags |= TDF_SHOW_MARQUEE_PROGRESS_BAR | TDF_CALLBACK_TIMER;
        cfg.dwCommonButtons = TDCBF_CANCEL_BUTTON;
        cfg.pfCallback = Some(progress_events);
        // SAFETY: as in `confirm`; the callback only touches the dialog it is given.
        unsafe { TaskDialogIndirect(&cfg, null_mut(), null_mut(), null_mut()) };
        worker.join().expect("install worker panicked")
    })
}
