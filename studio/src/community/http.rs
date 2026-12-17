//! Transport for the community library (ADR-022): a trait with a WinHTTP implementation
//! for `https://` addresses and a folder implementation for local paths, plus SHA-256
//! through the OS (BCrypt).
//!
//! WinHTTP rules: GET only, `OpenChroma/<version>` user agent, automatic proxy, TLS from
//! the OS, HTTPS only (redirects to HTTP refused and the final address checked), 10 s
//! timeouts, no cookies, no credentials, no query strings. Bodies are capped while they
//! are read, so an oversized answer is never held in memory.

use std::{io::Read, path::Path, time::Duration};

/// One GET of `target` (an `https://` URL or an absolute file path), at most `cap` bytes.
pub trait Fetch: Send + Sync {
    fn get(&self, target: &str, cap: usize) -> Result<Vec<u8>, String>;
}

/// Picks WinHTTP for `https://` addresses and the folder reader for everything else.
pub struct Transport;

impl Fetch for Transport {
    fn get(&self, target: &str, cap: usize) -> Result<Vec<u8>, String> {
        if is_https(target) {
            WinHttp.get(target, cap)
        } else {
            Folder.get(target, cap)
        }
    }
}

pub fn is_https(text: &str) -> bool {
    text.len() > 8 && text[..8].eq_ignore_ascii_case("https://")
}

/// Local folder libraries: plain file reads, capped.
pub struct Folder;

impl Fetch for Folder {
    fn get(&self, target: &str, cap: usize) -> Result<Vec<u8>, String> {
        let path = Path::new(target);
        if !path.is_absolute() || target.contains("://") {
            return Err("A folder library needs a full folder path".into());
        }
        let meta = std::fs::metadata(path).map_err(|_| format!("{} was not found", show(path)))?;
        if !meta.is_file() {
            return Err(format!("{} is not a file", show(path)));
        }
        if meta.len() > cap as u64 {
            return Err(too_large(cap));
        }
        let f = std::fs::File::open(path).map_err(|e| format!("{} ({e})", show(path)))?;
        let mut buf = Vec::new();
        f.take(cap as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|e| e.to_string())?;
        if buf.len() > cap {
            return Err(too_large(cap));
        }
        Ok(buf)
    }
}

fn show(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn too_large(cap: usize) -> String {
    if cap >= 1024 * 1024 {
        format!(
            "The answer is larger than {} MiB, so it was refused",
            cap / (1024 * 1024)
        )
    } else {
        format!(
            "The answer is larger than {} KiB, so it was refused",
            cap / 1024
        )
    }
}

pub const TIMEOUT_MS: i32 = 10_000;
/// Whole request, for a server that drips bytes just under the per-read timeout.
const DEADLINE: Duration = Duration::from_secs(30);

pub fn user_agent() -> String {
    format!("OpenChroma/{}", env!("CARGO_PKG_VERSION"))
}

/// `https://host[:port]/path` split into its parts. User names, passwords, query strings
/// and fragments are refused; the path must be plain printable ASCII.
pub fn split_https(url: &str) -> Result<(String, u16, String), String> {
    if !is_https(url) {
        return Err("Only https:// addresses are used".into());
    }
    let rest = &url[8..];
    if rest.contains(['?', '#']) {
        return Err("Library addresses may not contain ? or #".into());
    }
    if !rest.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("The address contains spaces or characters that are not allowed".into());
    }
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if authority.contains('@') {
        return Err("Addresses with a user name or password are not used".into());
    }
    let (host, port) = match authority.split_once(':') {
        Some((h, p)) => {
            let port: u16 = p
                .parse()
                .ok()
                .filter(|&p| p > 0)
                .ok_or("The address has an invalid port")?;
            (h, port)
        }
        None => (authority, 443),
    };
    // Host names and IPv4 addresses only.
    if host.is_empty()
        || host.starts_with(['.', '-'])
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return Err("The address has no valid host name".into());
    }
    Ok((host.to_string(), port, path.to_string()))
}

/// WinHTTP through `windows-sys`: the OS TLS stack, certificate store and proxy settings.
pub struct WinHttp;

impl Fetch for WinHttp {
    fn get(&self, target: &str, cap: usize) -> Result<Vec<u8>, String> {
        win::get(target, cap)
    }
}

mod win {
    use super::{DEADLINE, TIMEOUT_MS, split_https, too_large, user_agent};
    use std::{ffi::c_void, ptr::null, time::Instant};
    use windows_sys::Win32::{
        Foundation::GetLastError,
        Networking::WinHttp::{
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
            WINHTTP_DISABLE_AUTHENTICATION, WINHTTP_DISABLE_COOKIES, WINHTTP_FLAG_SECURE,
            WINHTTP_OPTION_AUTOLOGON_POLICY, WINHTTP_OPTION_DISABLE_FEATURE,
            WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
            WINHTTP_OPTION_URL, WINHTTP_QUERY_CONTENT_LENGTH, WINHTTP_QUERY_FLAG_NUMBER,
            WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen,
            WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpQueryOption, WinHttpReadData,
            WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
        },
    };

    /// Closes a WinHTTP handle on drop.
    struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: a handle returned by WinHttpOpen/Connect/OpenRequest, closed once.
                unsafe { WinHttpCloseHandle(self.0) };
            }
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn failed(what: &str) -> String {
        // SAFETY: reads the calling thread's last error.
        let code = unsafe { GetLastError() };
        let why = match code {
            12002 => "the server did not answer within 10 seconds",
            12007 => "the server name could not be found (are you online?)",
            12029 | 12030 => "the connection failed",
            12156 => "the server tried to redirect to an insecure address",
            12175 | 12037 | 12038 | 12044 | 12045 | 12057 | 12169 | 12179 => {
                "the secure connection could not be verified"
            }
            12180 => "the proxy could not be found",
            _ => "",
        };
        if why.is_empty() {
            format!("Couldn't reach the library ({what} failed, error {code})")
        } else {
            format!("Couldn't reach the library: {why}")
        }
    }

    fn set_u32(h: *mut c_void, option: u32, value: u32) -> bool {
        // SAFETY: `value` outlives the call and its size is passed.
        unsafe { WinHttpSetOption(h, option, (&value as *const u32).cast(), 4) != 0 }
    }

    fn query_number(req: *mut c_void, level: u32) -> Option<u32> {
        let mut value = 0u32;
        let mut len = 4u32;
        // SAFETY: a 4-byte out buffer with its length, as WINHTTP_QUERY_FLAG_NUMBER expects.
        let ok = unsafe {
            WinHttpQueryHeaders(
                req,
                level | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&mut value as *mut u32).cast(),
                &mut len,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(value)
    }

    /// The address the response finally came from (after any redirects).
    fn final_url(req: *mut c_void) -> Option<String> {
        let mut buf = vec![0u16; 2048];
        let mut len = (buf.len() * 2) as u32;
        // SAFETY: the buffer and its byte length are valid for the call.
        let ok = unsafe {
            WinHttpQueryOption(req, WINHTTP_OPTION_URL, buf.as_mut_ptr().cast(), &mut len)
        };
        if ok == 0 {
            return None;
        }
        let n = (len as usize / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..n]);
        Some(s.trim_end_matches('\0').to_string())
    }

    pub fn get(url: &str, cap: usize) -> Result<Vec<u8>, String> {
        let (host, port, path) = split_https(url)?;
        let started = Instant::now();
        let agent = wide(&user_agent());
        let host_w = wide(&host);
        let path_w = wide(&path);
        let verb = wide("GET");
        // SAFETY: every pointer passed below is a NUL-terminated UTF-16 string or a value
        // that lives until the call returns; handles are closed by `Handle` in reverse order.
        unsafe {
            let session = Handle(WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            ));
            if session.0.is_null() {
                return Err(failed("WinHttpOpen"));
            }
            WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS);
            set_u32(
                session.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP,
            );
            let connect = Handle(WinHttpConnect(session.0, host_w.as_ptr(), port, 0));
            if connect.0.is_null() {
                return Err(failed("WinHttpConnect"));
            }
            let req = Handle(WinHttpOpenRequest(
                connect.0,
                verb.as_ptr(),
                path_w.as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE,
            ));
            if req.0.is_null() {
                return Err(failed("WinHttpOpenRequest"));
            }
            // No cookies and no automatic logon or authentication of any kind.
            set_u32(
                req.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_AUTHENTICATION,
            );
            set_u32(
                req.0,
                WINHTTP_OPTION_AUTOLOGON_POLICY,
                WINHTTP_AUTOLOGON_SECURITY_LEVEL_HIGH,
            );
            if WinHttpSendRequest(req.0, null(), 0, null(), 0, 0, 0) == 0 {
                return Err(failed("Sending the request"));
            }
            if WinHttpReceiveResponse(req.0, std::ptr::null_mut()) == 0 {
                return Err(failed("Receiving the answer"));
            }
            match final_url(req.0) {
                Some(u) if super::is_https(&u) => {}
                _ => return Err("The library redirected to an address that is not https://".into()),
            }
            let status = query_number(req.0, WINHTTP_QUERY_STATUS_CODE).unwrap_or(0);
            if status != 200 {
                return Err(match status {
                    404 => "The library has no file at that address (HTTP 404)".into(),
                    0 => "The library sent no valid answer".into(),
                    s => format!("The library answered with HTTP {s}"),
                });
            }
            if let Some(len) = query_number(req.0, WINHTTP_QUERY_CONTENT_LENGTH)
                && len as usize > cap
            {
                return Err(too_large(cap));
            }
            let mut body = Vec::new();
            let mut chunk = vec![0u8; 16 * 1024];
            loop {
                if started.elapsed() > DEADLINE {
                    return Err("Couldn't reach the library: the download took too long".into());
                }
                let mut read = 0u32;
                if WinHttpReadData(
                    req.0,
                    chunk.as_mut_ptr().cast(),
                    chunk.len() as u32,
                    &mut read,
                ) == 0
                {
                    return Err(failed("Reading the answer"));
                }
                if read == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..read as usize]);
                if body.len() > cap {
                    return Err(too_large(cap));
                }
            }
            Ok(body)
        }
    }
}

/// SHA-256 through the OS (BCrypt, the SHA-256 pseudo-handle of Windows 10 and later).
pub fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let len = u32::try_from(data.len()).map_err(|_| "Too much data to hash")?;
    let mut out = [0u8; 32];
    // SAFETY: input and output buffers are valid for the lengths passed; no secret (no HMAC).
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            data.as_ptr(),
            len,
            out.as_mut_ptr(),
            32,
        )
    };
    if status < 0 {
        return Err(format!(
            "Windows could not compute a checksum ({status:#x})"
        ));
    }
    Ok(out)
}

#[cfg(test)]
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timed<T>(f: impl FnOnce() -> T) -> (T, std::time::Duration) {
        let t = std::time::Instant::now();
        let v = f();
        (v, t.elapsed())
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            hex(&sha256(b"").unwrap()),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc").unwrap()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // FIPS 180-2 two-block vector.
        assert_eq!(
            hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq").unwrap()),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn https_split_refuses_what_it_should() {
        assert_eq!(
            split_https("https://example.com/a/index.json").unwrap(),
            ("example.com".into(), 443, "/a/index.json".into())
        );
        assert_eq!(
            split_https("HTTPS://example.com:8443").unwrap(),
            ("example.com".into(), 8443, "/".into())
        );
        for bad in [
            "http://example.com/index.json",
            "https://user:pw@example.com/index.json",
            "https://example.com/index.json?x=1",
            "https://example.com/index.json#top",
            "https://example.com/a b.json",
            "https:///index.json",
            "https://exa_mple.com/",
            "https://example.com:0/",
            "https://example.com:99999/",
            "ftp://example.com/",
            "file:///C:/x",
        ] {
            assert!(split_https(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn folder_reads_are_capped() {
        let dir = std::env::temp_dir().join(format!(
            "openchroma-test-folder-{}-{}",
            std::process::id(),
            chroma_core::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let small = dir.join("small.json");
        std::fs::write(&small, b"{}").unwrap();
        let big = dir.join("big.json");
        std::fs::write(&big, vec![b' '; 2049]).unwrap();
        assert_eq!(Folder.get(small.to_str().unwrap(), 2048).unwrap(), b"{}");
        assert!(
            Folder
                .get(big.to_str().unwrap(), 2048)
                .unwrap_err()
                .contains("larger")
        );
        assert!(Folder.get(dir.to_str().unwrap(), 2048).is_err());
        assert!(Folder.get("relative/index.json", 2048).is_err());
        assert!(
            Folder
                .get(dir.join("missing.json").to_str().unwrap(), 2048)
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One real HTTPS GET of a small public page through WinHTTP. Network: run on demand.
    #[test]
    #[ignore = "makes one HTTPS request to a public site"]
    fn live_https_get() {
        let url = "https://raw.githubusercontent.com/github/gitignore/main/README.md";
        let (body, took) = timed(|| WinHttp.get(url, 1024 * 1024));
        let body = body.unwrap();
        println!("GET {url}: {} bytes in {took:?}", body.len());
        assert!(!body.is_empty());
        assert!(String::from_utf8_lossy(&body).contains("gitignore"));
        // The cap holds against a real server too.
        let err = WinHttp.get(url, 64).unwrap_err();
        assert!(err.contains("larger"), "{err}");
        // Plain HTTP is never attempted.
        assert!(WinHttp.get("http://example.com/", 1024).is_err());
    }
}
