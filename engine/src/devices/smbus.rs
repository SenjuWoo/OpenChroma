//! System Management Bus access for DRAM lighting, through the PawnIO driver
//! (ADR-013). Never WinRing0.
//!
//! PawnIO's device only opens for administrators, so this is available only while the
//! engine runs elevated (the "Start with Windows" admin task). `PawnIOLib.dll` is
//! loaded from the PawnIO install at run time. The signed `SmbusPIIX4` module (AMD FCH
//! SMBus, LGPL-2.1, vendor/pawnio-modules) is embedded. Every transaction holds the
//! machine-wide `Access_SMBUS.HTP.Method` mutex that other hardware tools share.

use super::Fault;
use std::ffi::CString;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::{HSTRING, PCSTR, PCWSTR};

const MODULE: &[u8] = include_bytes!("../../../vendor/pawnio-modules/SmbusPIIX4.bin");
const SHARED_MUTEX: &str = "Global\\Access_SMBUS.HTP.Method";
const MUTEX_WAIT_MS: u32 = 200;

/// SMBus protocol codes of the PawnIO SMBus modules.
const QUICK_BYTE: u64 = 1;
const BYTE_DATA: u64 = 2;
const WORD_DATA: u64 = 3;
const BLOCK_DATA: u64 = 5;
const READ: u64 = 1;
const WRITE: u64 = 0;

/// Addresses that DDR5 modules use for the SPD hub (0x50-0x57), PMIC (0x48-0x4F) and
/// thermal sensors (0x10-0x17, 0x18-0x1F). Nothing in OpenChroma ever addresses them;
/// [`Pawn::xfer`] refuses them as a last line of defence.
pub fn is_protected(address: u8) -> bool {
    matches!(address, 0x10..=0x1F | 0x48..=0x57)
}

/// SMBus operations the DRAM protocol uses. Implemented by PawnIO and by test fakes.
pub trait Smbus: Send + Sync {
    /// Receive byte: a plain read with no command, used to see if anything answers.
    fn read_byte(&self, address: u8) -> Result<u8, Fault>;
    fn read_byte_data(&self, address: u8, command: u8) -> Result<u8, Fault>;
    fn write_byte_data(&self, address: u8, command: u8, value: u8) -> Result<(), Fault>;
    fn write_word_data(&self, address: u8, command: u8, value: u16) -> Result<(), Fault>;
    fn write_block_data(&self, address: u8, command: u8, data: &[u8]) -> Result<(), Fault>;
    /// Holds the machine-wide SMBus mutex until the returned value drops, so a register
    /// select and the access that depends on it cannot be split by another program.
    /// Transfers inside re-enter the same (recursive) mutex.
    fn hold(&self) -> Result<Hold<'_>, Fault> {
        Ok(Hold(None))
    }
}

/// Why the bus could not be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BusError {
    /// PawnIO is not installed: nothing to report.
    Absent,
    /// It will not work in this process (no admin rights, unsupported chipset).
    Unavailable(String),
    /// It may work on a later attempt (driver still starting, bus busy).
    Transient(String),
}

/// See [`Smbus::hold`].
pub struct Hold<'a>(#[allow(dead_code, reason = "held for its Drop")] Option<SharedGuard<'a>>);

type RawFn = unsafe extern "system" fn() -> isize;
type OpenFn = unsafe extern "system" fn(*mut HANDLE) -> i32;
type LoadFn = unsafe extern "system" fn(HANDLE, *const u8, usize) -> i32;
type ExecuteFn = unsafe extern "system" fn(
    HANDLE,
    *const i8,
    *const u64,
    usize,
    *mut u64,
    usize,
    *mut usize,
) -> i32;
type CloseFn = unsafe extern "system" fn(HANDLE) -> i32;

/// One PawnIO executor with the SMBus module loaded, bound to the main SMBus port.
pub struct Pawn {
    inner: Mutex<PawnInner>,
    shared: SharedMutex,
    pub identity: String,
}

struct PawnInner {
    handle: HANDLE,
    execute: ExecuteFn,
    close: CloseFn,
}

// The executor handle is a kernel file handle; access is serialised by the mutex.
unsafe impl Send for PawnInner {}

impl Drop for PawnInner {
    fn drop(&mut self) {
        // SAFETY: the handle came from pawnio_open and is closed exactly once.
        unsafe { (self.close)(self.handle) };
    }
}

impl Pawn {
    /// The process-wide bus, opened on first use. Success and lasting failures are
    /// remembered; a transient failure is tried again on the next call.
    pub fn shared() -> Result<Arc<Pawn>, BusError> {
        static BUS: Mutex<Option<Result<Arc<Pawn>, BusError>>> = Mutex::new(None);
        let mut slot = BUS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(known) = slot.as_ref() {
            return known.clone();
        }
        let opened = Pawn::open().map(Arc::new);
        if !matches!(opened, Err(BusError::Transient(_))) {
            *slot = Some(opened.clone());
        }
        opened
    }

    fn open() -> Result<Self, BusError> {
        use BusError::{Transient, Unavailable};
        let dll = std::env::var_os("ProgramFiles")
            .map(|p| {
                std::path::PathBuf::from(p)
                    .join("PawnIO")
                    .join("PawnIOLib.dll")
            })
            .filter(|p| p.is_file())
            .ok_or(BusError::Absent)?;
        // SAFETY: loading the PawnIO user-mode library from its install folder; the
        // module stays loaded for the life of the process.
        let lib = unsafe { LoadLibraryW(PCWSTR(HSTRING::from(dll.as_os_str()).as_ptr())) }
            .map_err(|e| Unavailable(format!("PawnIOLib.dll: {e}")))?;
        let sym = |name: &[u8]| {
            // SAFETY: NUL-terminated export name.
            unsafe { GetProcAddress(lib, PCSTR(name.as_ptr())) }
                .ok_or_else(|| Unavailable("PawnIOLib.dll is missing an export".into()))
        };
        // SAFETY: signatures follow PawnIOLib.h (HRESULT STDAPICALLTYPE functions).
        let (open, load, execute, close): (OpenFn, LoadFn, ExecuteFn, CloseFn) = unsafe {
            (
                std::mem::transmute::<RawFn, OpenFn>(sym(b"pawnio_open\0")?),
                std::mem::transmute::<RawFn, LoadFn>(sym(b"pawnio_load\0")?),
                std::mem::transmute::<RawFn, ExecuteFn>(sym(b"pawnio_execute\0")?),
                std::mem::transmute::<RawFn, CloseFn>(sym(b"pawnio_close\0")?),
            )
        };
        let mut handle = HANDLE::default();
        // SAFETY: out-pointer to a local handle.
        let hr = unsafe { open(&mut handle) };
        if hr != 0 {
            return Err(if hr as u32 == 0x8007_0005 {
                Unavailable("the engine needs admin rights for memory lighting".into())
            } else {
                Transient(format!("PawnIO open failed (0x{:08X})", hr as u32))
            });
        }
        let inner = PawnInner {
            handle,
            execute,
            close,
        };
        // SAFETY: the blob is the embedded signed module.
        let hr = unsafe { load(inner.handle, MODULE.as_ptr(), MODULE.len()) };
        if hr != 0 {
            return Err(Unavailable(format!(
                "this chipset's SMBus is not supported (0x{:08X})",
                hr as u32
            )));
        }
        let shared = SharedMutex::create().map_err(Transient)?;
        let pawn = Pawn {
            inner: Mutex::new(inner),
            shared,
            identity: String::new(),
        };
        let mut out = [0u64; 3];
        pawn.execute("ioctl_identity", &[], &mut out)
            .map_err(|e| Transient(format!("SMBus identity: {e}")))?;
        let mut out1 = [0u64; 1];
        // Main port only; ports 2-4 remap a shared chipset register.
        pawn.locked(|| pawn.execute("ioctl_piix4_port_sel", &[0], &mut out1))
            .map_err(|e| Transient(format!("SMBus port: {e}")))?;
        Ok(Pawn {
            identity: format!(
                "AMD SMBus at 0x{:X} (PCI {:04X}:{:04X})",
                out[1],
                out[2] & 0xFFFF,
                (out[2] >> 16) & 0xFFFF
            ),
            ..pawn
        })
    }

    fn execute(&self, function: &str, input: &[u64], output: &mut [u64]) -> Result<usize, Fault> {
        let name = CString::new(function).expect("static function name");
        let inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let mut written = 0usize;
        // SAFETY: buffers are valid for the given entry counts.
        let hr = unsafe {
            (inner.execute)(
                inner.handle,
                name.as_ptr(),
                input.as_ptr(),
                input.len(),
                output.as_mut_ptr(),
                output.len(),
                &mut written,
            )
        };
        match hr as u32 {
            0 => Ok(written),
            // STATUS_IO_TIMEOUT as HRESULT (NT facility), or Win32 ERROR_TIMEOUT or
            // ERROR_SEM_TIMEOUT (what STATUS_IO_TIMEOUT becomes on the way out).
            0xD000_00B5 | 0x8007_05B4 | 0x8007_0079 => Err(Fault::Timeout),
            // STATUS_DEVICE_BUSY: the controller is still on another program's transfer.
            0x9000_0011 | 0x8007_00AA => Err(Fault::Busy),
            // No ACK, bus collision and the rest: the device did not take the transfer.
            code => Err(Fault::Io(format!("SMBus transfer failed (0x{code:08X})"))),
        }
    }

    fn locked<T>(&self, op: impl FnOnce() -> Result<T, Fault>) -> Result<T, Fault> {
        let _guard = self.shared.acquire()?;
        op()
    }

    fn xfer(
        &self,
        address: u8,
        read: bool,
        command: u8,
        protocol: u64,
        data: &[u64],
        out: &mut [u64],
    ) -> Result<(), Fault> {
        if address > 0x7F || is_protected(address) {
            return Err(Fault::Rejected(format!(
                "address 0x{address:02X} is never touched"
            )));
        }
        let mut input = vec![
            u64::from(address),
            if read { READ } else { WRITE },
            u64::from(command),
            protocol,
        ];
        input.extend_from_slice(data);
        self.locked(|| self.execute("ioctl_smbus_xfer", &input, out).map(|_| ()))
    }
}

impl Smbus for Pawn {
    fn hold(&self) -> Result<Hold<'_>, Fault> {
        // Win32 mutexes are recursive for the owning thread.
        Ok(Hold(Some(self.shared.acquire()?)))
    }

    fn read_byte(&self, address: u8) -> Result<u8, Fault> {
        let mut out = [0u64; 5];
        self.xfer(address, true, 0, QUICK_BYTE, &[], &mut out)?;
        Ok(out[0] as u8)
    }

    fn read_byte_data(&self, address: u8, command: u8) -> Result<u8, Fault> {
        let mut out = [0u64; 5];
        self.xfer(address, true, command, BYTE_DATA, &[], &mut out)?;
        Ok(out[0] as u8)
    }

    fn write_byte_data(&self, address: u8, command: u8, value: u8) -> Result<(), Fault> {
        let mut out = [0u64; 1];
        self.xfer(
            address,
            false,
            command,
            BYTE_DATA,
            &[u64::from(value)],
            &mut out,
        )
    }

    fn write_word_data(&self, address: u8, command: u8, value: u16) -> Result<(), Fault> {
        let mut out = [0u64; 1];
        self.xfer(
            address,
            false,
            command,
            WORD_DATA,
            &[u64::from(value)],
            &mut out,
        )
    }

    fn write_block_data(&self, address: u8, command: u8, data: &[u8]) -> Result<(), Fault> {
        if data.is_empty() || data.len() > 32 {
            return Err(Fault::Rejected("SMBus block must be 1-32 bytes".into()));
        }
        // Length byte then data, packed little-endian into five u64 cells.
        let mut bytes = [0u8; 40];
        bytes[0] = data.len() as u8;
        bytes[1..=data.len()].copy_from_slice(data);
        let cells: Vec<u64> = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| u64::from_le_bytes(*c))
            .collect();
        let mut out = [0u64; 1];
        self.xfer(address, false, command, BLOCK_DATA, &cells, &mut out)
    }
}

/// The machine-wide SMBus mutex shared with other hardware tools.
struct SharedMutex(HANDLE);

unsafe impl Send for SharedMutex {}
unsafe impl Sync for SharedMutex {}

impl SharedMutex {
    fn create() -> Result<Self, String> {
        // SAFETY: named mutex, default security (the engine is elevated here).
        unsafe { CreateMutexW(None, false, &HSTRING::from(SHARED_MUTEX)) }
            .map(SharedMutex)
            .map_err(|e| format!("SMBus mutex: {e}"))
    }

    fn acquire(&self) -> Result<SharedGuard<'_>, Fault> {
        // SAFETY: valid mutex handle.
        let wait = unsafe { WaitForSingleObject(self.0, MUTEX_WAIT_MS) };
        if wait == WAIT_OBJECT_0 || wait == WAIT_ABANDONED {
            Ok(SharedGuard(self))
        } else {
            Err(Fault::Busy)
        }
    }
}

impl Drop for SharedMutex {
    fn drop(&mut self) {
        // SAFETY: owned handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

pub struct SharedGuard<'a>(&'a SharedMutex);

impl Drop for SharedGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: this thread owns the mutex.
        let _ = unsafe { ReleaseMutex(self.0.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spd_pmic_and_sensor_addresses_are_protected() {
        for a in (0x10..=0x1F).chain(0x48..=0x57) {
            assert!(is_protected(a), "0x{a:02X}");
        }
        for a in 0x70..=0x77 {
            assert!(!is_protected(a));
        }
    }
}
