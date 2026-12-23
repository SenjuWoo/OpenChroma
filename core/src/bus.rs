//! Session-local shared memory channels, named events and instance locks.
//!
//! Every object lives in the `Local\` namespace of the signed-in session and exists only
//! while some process holds a handle. Nothing is written to disk and no socket is opened.

use std::{io, ptr::null};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
        WAIT_ABANDONED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SDDL_REVISION_1,
        },
        GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
        TokenUser,
    },
    System::{Memory::*, Threading::*},
};

const MAGIC: u32 = 0x4F43_4831; // "OCH1"

/// Security for every object: full access for the signed-in user (elevated or not),
/// SYSTEM and administrators, and a Medium integrity label so a normal studio can still
/// open objects an elevated engine created (and the reverse).
fn shared_attributes() -> *const SECURITY_ATTRIBUTES {
    struct Attrs(SECURITY_ATTRIBUTES);
    // The descriptor is created once and never freed; the pointer is only read.
    unsafe impl Send for Attrs {}
    unsafe impl Sync for Attrs {}
    static ATTRS: std::sync::OnceLock<Option<Attrs>> = std::sync::OnceLock::new();
    ATTRS
        .get_or_init(|| {
            let user = current_user_sid()?;
            let sddl: Vec<u16> =
                format!("D:(A;;GA;;;{user})(A;;GA;;;SY)(A;;GA;;;BA)S:(ML;;NW;;;ME)\0")
                    .encode_utf16()
                    .collect();
            let mut descriptor: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
            // SAFETY: `sddl` is NUL-terminated; the descriptor is leaked on purpose.
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    std::ptr::null_mut(),
                )
            };
            (ok != 0).then_some({
                Attrs(SECURITY_ATTRIBUTES {
                    nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: descriptor,
                    bInheritHandle: 0,
                })
            })
        })
        .as_ref()
        .map_or(null(), |a| &a.0 as *const SECURITY_ATTRIBUTES)
}

/// String SID of the user this process runs as.
fn current_user_sid() -> Option<String> {
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let token = Handle(token);
        // u64 cells keep TOKEN_USER properly aligned.
        let mut buf = vec![0u64; 64];
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token.0,
            TokenUser,
            buf.as_mut_ptr().cast(),
            (buf.len() * 8) as u32,
            &mut len,
        );
        if ok == 0 {
            return None;
        }
        let user = &*buf.as_ptr().cast::<TOKEN_USER>();
        let mut text: windows_sys::core::PWSTR = std::ptr::null_mut();
        if ConvertSidToStringSidW(user.User.Sid, &mut text) == 0 {
            return None;
        }
        let len = (0..).take_while(|&i| *text.add(i) != 0).count();
        let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, len));
        LocalFree(text.cast());
        Some(sid)
    }
}
const HEADER: usize = 16;

pub fn object_name(suffix: &str) -> Vec<u16> {
    format!("Local\\OpenChroma.v1.{suffix}\0")
        .encode_utf16()
        .collect()
}

struct Handle(HANDLE);

// Kernel handles may be used from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Handle {
    fn checked(h: HANDLE) -> io::Result<Self> {
        if h.is_null() || h == INVALID_HANDLE_VALUE {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(h))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

struct View(MEMORY_MAPPED_VIEW_ADDRESS, usize);

unsafe impl Send for View {}
unsafe impl Sync for View {}

impl Drop for View {
    fn drop(&mut self) {
        unsafe { UnmapViewOfFile(self.0) };
    }
}

struct Guard<'a>(&'a Handle);

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.0) };
    }
}

/// A single-slot, latest-value message channel. Writers replace the payload; readers
/// copy it out together with a sequence number that increases on every write.
pub struct Channel {
    mutex: Handle,
    _map: Handle,
    view: View,
    last_seq: u64,
}

impl Channel {
    /// Creates the channel or opens it if another process already created it. Both
    /// sides use the same `capacity`.
    pub fn open(name: &str, capacity: usize) -> io::Result<Self> {
        let total = capacity + HEADER;
        let mutex_name = object_name(&format!("{name}.lock"));
        let map_name = object_name(name);
        unsafe {
            let mutex = Handle::checked(CreateMutexW(shared_attributes(), 0, mutex_name.as_ptr()))?;
            let map = Handle::checked(CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                shared_attributes(),
                PAGE_READWRITE,
                0,
                total as u32,
                map_name.as_ptr(),
            ))?;
            let view = MapViewOfFile(map.0, FILE_MAP_ALL_ACCESS, 0, 0, total);
            if view.Value.is_null() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self {
                mutex,
                _map: map,
                view: View(view, total),
                last_seq: 0,
            })
        }
    }

    fn lock(&self, timeout_ms: u32) -> Option<Guard<'_>> {
        let r = unsafe { WaitForSingleObject(self.mutex.0, timeout_ms) };
        matches!(r, WAIT_OBJECT_0 | WAIT_ABANDONED).then(|| Guard(&self.mutex))
    }

    fn bytes(&self) -> &[u8] {
        // The view maps exactly `self.view.1` bytes for the lifetime of `self`; callers
        // hold the cross-process mutex while reading.
        unsafe { std::slice::from_raw_parts(self.view.0.Value.cast::<u8>(), self.view.1) }
    }

    pub fn capacity(&self) -> usize {
        self.view.1 - HEADER
    }

    /// Replaces the payload. Returns the new sequence number.
    pub fn write(&mut self, payload: &[u8]) -> io::Result<u64> {
        if payload.len() > self.capacity() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "message exceeds channel capacity",
            ));
        }
        let (ptr, len) = (self.view.0.Value.cast::<u8>(), self.view.1);
        let _guard = self
            .lock(50)
            .ok_or_else(|| io::Error::new(io::ErrorKind::WouldBlock, "channel busy"))?;
        // Exclusive access: the mapping is valid for `len` bytes and the mutex is held.
        let bytes = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
        let magic = u32::from_le_bytes(bytes[0..4].try_into().unwrap());
        let prev = if magic == MAGIC {
            u64::from_le_bytes(bytes[8..16].try_into().unwrap())
        } else {
            0
        };
        let seq = prev + 1;
        bytes[HEADER..HEADER + payload.len()].copy_from_slice(payload);
        bytes[4..8].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        bytes[8..16].copy_from_slice(&seq.to_le_bytes());
        bytes[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        drop(_guard);
        self.last_seq = seq;
        Ok(seq)
    }

    /// Copies the payload out if it changed since the last `read_new`/`write` on this
    /// handle. The lock is held only for the copy; an unchanged payload is not copied.
    pub fn read_new(&mut self, buf: &mut Vec<u8>) -> Option<u64> {
        let seq = self.copy_unless(Some(self.last_seq), buf)?;
        self.last_seq = seq;
        Some(seq)
    }

    /// Copies the current payload into `buf`. Returns its sequence number, or `None` if
    /// nothing was ever written or the lock timed out.
    pub fn read(&self, buf: &mut Vec<u8>) -> Option<u64> {
        self.copy_unless(None, buf)
    }

    /// Copies the payload unless its sequence number is `seen` (then `buf` stays as it is).
    fn copy_unless(&self, seen: Option<u64>, buf: &mut Vec<u8>) -> Option<u64> {
        let _guard = self.lock(20)?;
        let bytes = self.bytes();
        if u32::from_le_bytes(bytes[0..4].try_into().unwrap()) != MAGIC {
            return None;
        }
        let len = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        let seq = u64::from_le_bytes(bytes[8..16].try_into().unwrap());
        if seen == Some(seq) {
            return None;
        }
        let payload = bytes.get(HEADER..HEADER + len)?;
        buf.clear();
        buf.extend_from_slice(payload);
        Some(seq)
    }
}

/// A named auto-reset event.
pub struct Event(Handle);

impl Event {
    /// The OS handle, for waits combined with a message loop. Owned by this `Event`.
    pub fn raw(&self) -> HANDLE {
        self.0.0
    }

    pub fn open(name: &str) -> io::Result<Self> {
        let name = object_name(&format!("{name}.event"));
        Ok(Self(Handle::checked(unsafe {
            CreateEventW(shared_attributes(), 0, 0, name.as_ptr())
        })?))
    }

    pub fn set(&self) {
        unsafe { SetEvent(self.0.0) };
    }

    pub fn wait(&self, timeout_ms: u32) -> bool {
        unsafe { WaitForSingleObject(self.0.0, timeout_ms) == WAIT_OBJECT_0 }
    }

    /// Waits for any of `events`; returns the index of the first signalled one.
    pub fn wait_any(events: &[&Event], timeout_ms: u32) -> Option<usize> {
        let handles: Vec<HANDLE> = events.iter().map(|e| e.0.0).collect();
        let r = unsafe {
            WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, timeout_ms)
        };
        if r == WAIT_TIMEOUT {
            return None;
        }
        let index = r.wrapping_sub(WAIT_OBJECT_0) as usize;
        (index < events.len()).then_some(index)
    }
}

/// A named mutex shared by processes for short critical sections (settings writes).
pub struct Lock {
    handle: Handle,
}

/// Holds a [`Lock`]; releases it on drop.
pub struct LockGuard<'a>(&'a Lock);

impl Lock {
    pub fn open(name: &str) -> io::Result<Self> {
        let name = object_name(&format!("{name}.lock"));
        let handle = unsafe { CreateMutexW(shared_attributes(), 0, name.as_ptr()) };
        Ok(Self {
            handle: Handle::checked(handle)?,
        })
    }

    /// Waits up to `timeout_ms` for the lock. An abandoned lock (its holder died) is
    /// taken over.
    pub fn acquire(&self, timeout_ms: u32) -> io::Result<LockGuard<'_>> {
        match unsafe { WaitForSingleObject(self.handle.0, timeout_ms) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(LockGuard(self)),
            WAIT_TIMEOUT => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "another OpenChroma window is saving settings",
            )),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

impl Drop for LockGuard<'_> {
    fn drop(&mut self) {
        unsafe { ReleaseMutex(self.0.handle.0) };
    }
}

/// A named mutex held for the lifetime of a process role (engine, studio, capture).
pub struct Instance {
    _handle: Handle,
}

impl Instance {
    /// Acquires the role; fails with `AlreadyExists` if another process holds it.
    pub fn acquire(role: &str) -> io::Result<Self> {
        // The name buffer must outlive the GetLastError check.
        let name = object_name(&format!("{role}.instance"));
        let handle = unsafe { CreateMutexW(shared_attributes(), 0, name.as_ptr()) };
        let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
        let handle = Handle::checked(handle)?;
        if already {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("{role} is already running"),
            ));
        }
        Ok(Self { _handle: handle })
    }

    /// Whether some process currently holds `role`.
    pub fn is_held(role: &str) -> bool {
        let name = object_name(&format!("{role}.instance"));
        let h = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
        if h.is_null() {
            return false;
        }
        unsafe { CloseHandle(h) };
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique(tag: &str) -> String {
        format!("test.{tag}.{}.{}", std::process::id(), crate::now_ms())
    }

    #[test]
    fn channel_round_trip_sequence_and_capacity() {
        let name = unique("chan");
        let mut writer = Channel::open(&name, 64).unwrap();
        let mut reader = Channel::open(&name, 64).unwrap();
        let mut buf = Vec::new();
        assert_eq!(reader.read_new(&mut buf), None);
        assert_eq!(writer.write(b"hello").unwrap(), 1);
        assert_eq!(reader.read_new(&mut buf), Some(1));
        assert_eq!(buf, b"hello");
        assert_eq!(
            reader.read_new(&mut buf),
            None,
            "unchanged payload is not re-delivered"
        );
        writer.write(b"x").unwrap();
        assert_eq!(reader.read_new(&mut buf), Some(2));
        assert_eq!(buf, b"x");
        assert!(writer.write(&[0; 65]).is_err());
    }

    #[test]
    fn events_and_instances() {
        let name = unique("evt");
        let a = Event::open(&name).unwrap();
        let b = Event::open(&name).unwrap();
        assert!(!b.wait(0));
        a.set();
        assert!(b.wait(0));
        assert!(!b.wait(0), "auto-reset");
        let other = Event::open(&unique("evt2")).unwrap();
        other.set();
        assert_eq!(Event::wait_any(&[&a, &other], 0), Some(1));

        let role = unique("role");
        assert!(!Instance::is_held(&role));
        let held = Instance::acquire(&role).unwrap();
        assert!(Instance::is_held(&role));
        assert_eq!(
            Instance::acquire(&role).err().map(|e| e.kind()),
            Some(io::ErrorKind::AlreadyExists)
        );
        drop(held);
        assert!(!Instance::is_held(&role));
    }
}
