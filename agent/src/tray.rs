//! The notification-area icon (ADR-015): drawn from the brand ring, three looks,
//! re-added when Explorer restarts.

use crate::menu::Item;
use chroma_core::brand::{self, Look};
use std::{ffi::c_void, mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS,
        DeleteObject, GetDC, ReleaseDC,
    },
    UI::{
        Shell::{
            NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO,
            NIIF_RESPECT_QUIET_TIME, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
            NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
        },
        WindowsAndMessaging::{
            AppendMenuW, CreateIconIndirect, CreatePopupMenu, DestroyIcon, DestroyMenu,
            GetCursorPos, GetSystemMetrics, HICON, HMENU, ICONINFO, MF_CHECKED, MF_POPUP,
            MF_SEPARATOR, MF_STRING, PostMessageW, SM_CXSMICON, SetForegroundWindow,
            SetMenuDefaultItem, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_NULL,
        },
    },
};

/// Message the shell sends for icon events.
pub const CALLBACK: u32 = 0x8000 + 1; // WM_APP + 1
const ID: u32 = 1;

pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    look: Option<Look>,
    tip: String,
    shown: bool,
}

fn wide_into<const N: usize>(dst: &mut [u16; N], text: &str) {
    let mut n = 0;
    for u in text.encode_utf16().take(N - 1) {
        dst[n] = u;
        n += 1;
    }
    dst[n] = 0;
}

/// Builds an icon from the brand ring at the small-icon size.
fn make_icon(look: Look) -> HICON {
    let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
    let rgba = brand::icon_rgba_look(size as u32, look);
    unsafe {
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            ..std::mem::zeroed()
        };
        let dc = GetDC(null_mut());
        let mut bits: *mut c_void = null_mut();
        let color = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        ReleaseDC(null_mut(), dc);
        if color.is_null() || bits.is_null() {
            return null_mut();
        }
        let dst = std::slice::from_raw_parts_mut(bits.cast::<u8>(), rgba.len());
        for (d, s) in dst
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(rgba.as_chunks::<4>().0)
        {
            d.copy_from_slice(&[s[2], s[1], s[0], s[3]]); // BGRA
        }
        let mask = CreateBitmap(size, size, 1, 1, null_mut());
        let icon_info = ICONINFO {
            fIcon: 1,
            xHotspot: 0,
            yHotspot: 0,
            hbmMask: mask,
            hbmColor: color,
        };
        let icon = CreateIconIndirect(&icon_info);
        DeleteObject(color);
        DeleteObject(mask);
        icon
    }
}

impl Tray {
    pub fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            icon: null_mut(),
            look: None,
            tip: String::new(),
            shown: false,
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        let mut d: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
        d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = self.hwnd;
        d.uID = ID;
        d
    }

    /// Shows or updates the icon. Call again after `TaskbarCreated` with `force`.
    pub fn show(&mut self, look: Look, tip: &str, force: bool) {
        if self.look != Some(look) {
            let icon = make_icon(look);
            if !icon.is_null() {
                if !self.icon.is_null() {
                    unsafe { DestroyIcon(self.icon) };
                }
                self.icon = icon;
                self.look = Some(look);
            }
        } else if self.shown && !force && self.tip == tip {
            return;
        }
        self.tip = tip.to_string();
        let mut d = self.data();
        d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = CALLBACK;
        d.hIcon = self.icon;
        wide_into(&mut d.szTip, tip);
        if self.shown && !force {
            unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
            return;
        }
        if force {
            unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
        }
        if unsafe { Shell_NotifyIconW(NIM_ADD, &d) } != 0 {
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            unsafe { Shell_NotifyIconW(NIM_SETVERSION, &d) };
            self.shown = true;
        }
    }

    pub fn hide(&mut self) {
        if self.shown {
            unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
            self.shown = false;
        }
    }

    pub fn shown(&self) -> bool {
        self.shown
    }

    /// One quiet notification balloon.
    pub fn balloon(&self, title: &str, text: &str) {
        if !self.shown {
            return;
        }
        let mut d = self.data();
        d.uFlags = NIF_INFO;
        d.dwInfoFlags = NIIF_INFO | NIIF_RESPECT_QUIET_TIME;
        wide_into(&mut d.szInfoTitle, title);
        wide_into(&mut d.szInfo, text);
        unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) };
    }
}

/// Shows `items` at the cursor and returns the chosen id (0 = dismissed). Runs a modal
/// loop that re-enters the window procedure.
pub fn popup(hwnd: HWND, items: &[Item]) -> u32 {
    {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return 0;
            }
            fill(menu, items);
            let mut at = POINT { x: 0, y: 0 };
            GetCursorPos(&mut at);
            // Required so the menu closes when the user clicks elsewhere.
            SetForegroundWindow(hwnd);
            let id = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                at.x,
                at.y,
                0,
                hwnd,
                std::ptr::null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
            id.max(0) as u32
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

unsafe fn fill(menu: HMENU, items: &[Item]) {
    for item in items {
        match item {
            Item::Separator => unsafe {
                AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            },
            Item::Action {
                id,
                label,
                checked,
                default,
            } => {
                let text = wide(label);
                let flags = MF_STRING | if *checked { MF_CHECKED } else { 0 };
                unsafe {
                    AppendMenuW(menu, flags, *id as usize, text.as_ptr());
                    if *default {
                        SetMenuDefaultItem(menu, *id, 0);
                    }
                }
            }
            Item::Submenu { label, items } => unsafe {
                let sub = CreatePopupMenu();
                if sub.is_null() {
                    continue;
                }
                fill(sub, items);
                let text = wide(label);
                AppendMenuW(menu, MF_POPUP, sub as usize, text.as_ptr());
            },
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.hide();
        if !self.icon.is_null() {
            unsafe { DestroyIcon(self.icon) };
        }
    }
}
