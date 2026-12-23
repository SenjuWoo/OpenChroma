//! ASUS motherboard "RGB LED S0 Switch": a BIOS setting that powers every onboard
//! light (board logo, 12 V and ARGB headers). Armoury Crate turns it off when its saved
//! profile is dark and on again when an effect is applied, so after Armoury Crate is
//! closed the board can stay dark for every other program. The engine reads it once at
//! start and turns it back on when it is off; it never turns it off.
//!
//! The setting is reached the way Armoury Crate reaches it: the ASUS ATK service's
//! `atkexCom.axdata` automation object (`iAcpiGetItem` / `iAcpiSetItem`). Boards
//! without that service are left alone.

use std::sync::mpsc;
use std::time::Duration;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CLSIDFromProgID, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, DISPATCH_METHOD, DISPPARAMS, IDispatch,
};
use windows::Win32::System::Variant::{VARENUM, VARIANT, VT_BYREF, VT_UI4};
use windows::core::{GUID, PCWSTR, w};

/// ATK item id of "RGB LED S0 Switch" (group 0x13): 1 = lights powered while running.
pub const RGB_LED_S0_SWITCH: u32 = 0x1306_0040;

/// What [`ensure_board_lighting`] found or did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardSwitch {
    /// The switch was already on.
    On,
    /// The switch was off and is on now.
    TurnedOn,
}

/// Reads the switch and turns it on when it is off. `Err` when the ATK service or the
/// item is not there (not an ASUS board, or Armoury Crate's service is not installed),
/// or the change did not stick. Runs on its own thread with a time limit, so a stuck
/// service cannot hold up the caller.
pub fn ensure_board_lighting() -> Result<BoardSwitch, String> {
    on_atk_thread(|atk| unsafe { switch_on(atk) })
}

/// Runs [`ensure_board_lighting`] beside the engine's start, so lights never wait for
/// it, and tries again while the ATK service is still starting (sign-in). The receiver
/// gets the final result once.
pub fn ensure_in_background() -> mpsc::Receiver<Result<BoardSwitch, String>> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("asus-board".into())
        .stack_size(128 * 1024)
        .spawn(move || {
            let mut tries = 1;
            let result = loop {
                match ensure_board_lighting() {
                    Err(why) if tries < TRIES && why != NOT_INSTALLED && why != NO_SWITCH => {
                        tries += 1;
                        std::thread::sleep(RETRY);
                    }
                    done => break done,
                }
            };
            let _ = tx.send(result);
        });
    rx
}

const NOT_INSTALLED: &str = "ASUS ATK service not installed";
const NO_SWITCH: &str = "the board has no RGB LED switch";
const TRIES: u32 = 4;
const RETRY: Duration = Duration::from_secs(15);

/// Reads the switch without changing it: 1 on, 0 off.
pub fn read_board_lighting() -> Result<u32, String> {
    on_atk_thread(|atk| unsafe { get_item(atk, RGB_LED_S0_SWITCH) })
}

fn on_atk_thread<T: Send + 'static>(
    job: impl FnOnce(&IDispatch) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("asus-atk".into())
        .spawn(move || {
            let init = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let result = unsafe { atk() }.and_then(|atk| job(&atk));
            if init.is_ok() {
                unsafe { CoUninitialize() };
            }
            let _ = tx.send(result);
        })
        .map_err(|e| e.to_string())?;
    rx.recv_timeout(Duration::from_secs(10))
        .unwrap_or_else(|_| Err("the ASUS ATK service did not answer".into()))
}

unsafe fn atk() -> Result<IDispatch, String> {
    let clsid =
        unsafe { CLSIDFromProgID(w!("atkexCom.axdata")) }.map_err(|_| NOT_INSTALLED.to_string())?;
    unsafe { CoCreateInstance(&clsid, None, CLSCTX_LOCAL_SERVER) }
        .map_err(|e| format!("ASUS ATK service unavailable ({e})"))
}

unsafe fn switch_on(atk: &IDispatch) -> Result<BoardSwitch, String> {
    match unsafe { get_item(atk, RGB_LED_S0_SWITCH) }? {
        1 => Ok(BoardSwitch::On),
        0 => {
            // Same call Armoury Crate makes: (id, value, option 1).
            unsafe {
                call(
                    atk,
                    w!("iAcpiSetItem"),
                    &mut [ui4(RGB_LED_S0_SWITCH), ui4(1), ui4(1)],
                )
            }?;
            match unsafe { get_item(atk, RGB_LED_S0_SWITCH) }? {
                1 => Ok(BoardSwitch::TurnedOn),
                other => Err(format!(
                    "the switch still reads {other} after turning it on"
                )),
            }
        }
        other => Err(format!("unexpected switch value {other}")),
    }
}

unsafe fn get_item(atk: &IDispatch, id: u32) -> Result<u32, String> {
    let mut value: u32 = u32::MAX;
    let mut out = VARIANT::default();
    unsafe {
        let v = &mut out.Anonymous.Anonymous;
        v.vt = VARENUM(VT_BYREF.0 | VT_UI4.0);
        v.Anonymous.pulVal = &mut value;
    }
    let ok = unsafe { call(atk, w!("iAcpiGetItem"), &mut [ui4(id), out]) }?;
    if ok == 0 {
        return Err(NO_SWITCH.into());
    }
    Ok(value)
}

fn ui4(value: u32) -> VARIANT {
    let mut v = VARIANT::default();
    unsafe {
        let inner = &mut v.Anonymous.Anonymous;
        inner.vt = VT_UI4;
        inner.Anonymous.ulVal = value;
    }
    v
}

/// Invokes a method by name with `args` in call order; returns its `long` result.
unsafe fn call(atk: &IDispatch, name: PCWSTR, args: &mut [VARIANT]) -> Result<u32, String> {
    let mut id = 0i32;
    unsafe { atk.GetIDsOfNames(&GUID::zeroed(), &name, 1, 0x0400, &mut id) }
        .map_err(|e| format!("ATK method missing ({e})"))?;
    // IDispatch takes the arguments last-first.
    args.reverse();
    let params = DISPPARAMS {
        rgvarg: args.as_mut_ptr(),
        rgdispidNamedArgs: std::ptr::null_mut(),
        cArgs: args.len() as u32,
        cNamedArgs: 0,
    };
    let mut result = VARIANT::default();
    let invoked = unsafe {
        atk.Invoke(
            id,
            &GUID::zeroed(),
            0x0400,
            DISPATCH_METHOD,
            &params,
            Some(&mut result),
            None,
            None,
        )
    };
    args.reverse();
    invoked.map_err(|e| format!("ATK call failed ({e})"))?;
    let inner = unsafe { &result.Anonymous.Anonymous };
    Ok(unsafe { inner.Anonymous.ulVal })
}
