//! Reactive typing (ADR-019): Raw Input for the keyboard collection, registered only
//! while an active effect needs key positions and lighting is on. Only the position of
//! a key-down goes out; characters, virtual keys, key-ups and repeats are dropped, and
//! nothing is ever logged or saved.

use chroma_core::{
    KeyEvent,
    bus::{Channel, Event},
    ipc::{self, KeyRing},
    keys,
};
use std::{ffi::c_void, mem::size_of};

/// Keys are captured only while an effect needs them, lighting is on and the engine
/// runs; otherwise the Raw Input registration is removed.
pub fn wanted(needs_keys: bool, lighting_on: bool, engine_alive: bool) -> bool {
    needs_keys && lighting_on && engine_alive
}
use windows_sys::Win32::{
    Foundation::HWND,
    UI::{
        Input::{
            GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT,
            RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEKEYBOARD, RegisterRawInputDevices,
        },
        WindowsAndMessaging::{RI_KEY_BREAK, RI_KEY_E0},
    },
};

pub struct Capture {
    registered: bool,
    ring: KeyRing,
    /// Make codes currently held, to drop auto-repeat. Cleared on key-up; at most a few.
    held: Vec<(u16, bool)>,
    channel: Channel,
    event: Event,
    scratch: Vec<u8>,
}

impl Capture {
    pub fn open() -> std::io::Result<Self> {
        Ok(Self {
            registered: false,
            ring: KeyRing::default(),
            held: Vec::new(),
            channel: ipc::channel(ipc::INPUT)?,
            event: Event::open(ipc::EVENT_INPUT)?,
            scratch: Vec::with_capacity(KeyRing::BYTES),
        })
    }

    pub fn registered(&self) -> bool {
        self.registered
    }

    /// Registers or removes the keyboard sink so it matches `wanted`.
    pub fn set(&mut self, hwnd: HWND, wanted: bool) {
        if wanted == self.registered {
            return;
        }
        let device = RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x06,
            dwFlags: if wanted {
                RIDEV_INPUTSINK
            } else {
                RIDEV_REMOVE
            },
            hwndTarget: if wanted { hwnd } else { std::ptr::null_mut() },
        };
        let ok =
            unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) } != 0;
        if ok {
            self.registered = wanted;
        }
        if !wanted {
            self.held.clear();
            self.ring = KeyRing {
                seq: self.ring.seq,
                keys: Vec::new(),
            };
            self.publish();
        }
    }

    /// Forgets which keys are down. The lock screen swallows key-ups (Win+L), and a key
    /// still counted as held would have its next press dropped as a repeat.
    pub fn forget_held(&mut self) {
        self.held.clear();
    }

    /// Handles `WM_INPUT`.
    pub fn on_input(&mut self, lparam: isize) {
        let mut raw: RAWINPUT = unsafe { std::mem::zeroed() };
        let mut size = size_of::<RAWINPUT>() as u32;
        let got = unsafe {
            GetRawInputData(
                lparam as HRAWINPUT,
                RID_INPUT,
                (&mut raw as *mut RAWINPUT).cast::<c_void>(),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if got == u32::MAX || raw.header.dwType != RIM_TYPEKEYBOARD {
            return;
        }
        let kb = unsafe { raw.data.keyboard };
        let code = (kb.MakeCode, u32::from(kb.Flags) & RI_KEY_E0 != 0);
        if u32::from(kb.Flags) & RI_KEY_BREAK != 0 {
            self.held.retain(|h| *h != code);
            return;
        }
        if self.held.contains(&code) {
            return; // auto-repeat
        }
        if self.held.len() >= 16 {
            self.held.remove(0);
        }
        self.held.push(code);
        if let Some([x, y]) = keys::position(code.0, code.1) {
            self.ring.push(KeyEvent {
                at_ms: chroma_core::now_ms(),
                x,
                y,
            });
            self.publish();
        }
    }

    fn publish(&mut self) {
        self.ring.encode(&mut self.scratch);
        if self.channel.write(&self.scratch).is_ok() {
            self.event.set();
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn not_registered_unless_needed() {
        assert!(super::wanted(true, true, true));
        for (needs, on, alive) in [
            (false, true, true),
            (true, false, true),
            (true, true, false),
            (false, false, false),
        ] {
            assert!(!super::wanted(needs, on, alive), "{needs} {on} {alive}");
        }
    }
}
