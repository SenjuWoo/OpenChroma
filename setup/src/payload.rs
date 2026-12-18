//! The packed program files inside the setup.
//!
//! Format (little-endian): `OCPKG1\0\0`, file count (u32), then per file: path length
//! (u16), UTF-8 path with `/` separators, unpacked size (u32), packed size (u32) and the
//! raw-DEFLATE data. `scripts/package.ps1` writes it.

use std::path::Path;

pub const MAGIC: &[u8; 8] = b"OCPKG1\0\0";
/// No program file comes near this; larger sizes mean a damaged payload.
const MAX_FILE: usize = 256 * 1024 * 1024;

pub struct Entry<'a> {
    pub path: &'a str,
    pub size: usize,
    pub data: &'a [u8],
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.0.len() < n {
            return Err("truncated".into());
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }
    fn u16(&mut self) -> Result<u16, String> {
        self.take(2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32, String> {
        self.take(4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

/// Relative path of plain names only: no drive, root, `.`/`..` or unusual characters.
pub fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        })
}

pub fn parse(bytes: &[u8]) -> Result<Vec<Entry<'_>>, String> {
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    let mut r = Reader(bytes);
    if r.take(8)? != MAGIC {
        return Err("unknown format".into());
    }
    let count = r.u32()?;
    let mut out = Vec::new();
    for _ in 0..count {
        let len = r.u16()? as usize;
        let path = std::str::from_utf8(r.take(len)?).map_err(|_| "bad name")?;
        if !safe_path(path) {
            return Err(format!("unsafe name {path:?}"));
        }
        let size = r.u32()? as usize;
        let packed = r.u32()? as usize;
        if size > MAX_FILE {
            return Err(format!("{path} is too large"));
        }
        out.push(Entry {
            path,
            size,
            data: r.take(packed)?,
        });
    }
    if !r.0.is_empty() {
        return Err("trailing data".into());
    }
    Ok(out)
}

/// Unpacks every entry below `dir`, checking each file's size.
pub fn extract(entries: &[Entry], dir: &Path) -> Result<(), String> {
    for e in entries {
        let bytes = miniz_oxide::inflate::decompress_to_vec_with_limit(e.data, e.size)
            .map_err(|err| format!("{}: {err:?}", e.path))?;
        if bytes.len() != e.size {
            return Err(format!("{} has the wrong size", e.path));
        }
        let target = dir.join(e.path.replace('/', "\\"));
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        std::fs::write(&target, bytes).map_err(|err| format!("{}: {err}", e.path))?;
    }
    Ok(())
}

#[cfg(test)]
pub fn pack(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (path, data) in files {
        let packed = miniz_oxide::deflate::compress_to_vec(data, 9);
        out.extend_from_slice(&(path.len() as u16).to_le_bytes());
        out.extend_from_slice(path.as_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        out.extend_from_slice(&packed);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_extracts_the_same_bytes() {
        let big = vec![42u8; 100_000];
        let packed = pack(&[("a.exe", b"hello"), ("licenses/x/COPYING", &big)]);
        let entries = parse(&packed).unwrap();
        assert_eq!(entries.len(), 2);
        let dir = std::env::temp_dir().join(format!("oc-payload-test-{}", std::process::id()));
        extract(&entries, &dir).unwrap();
        assert_eq!(std::fs::read(dir.join("a.exe")).unwrap(), b"hello");
        assert_eq!(
            std::fs::read(dir.join("licenses").join("x").join("COPYING")).unwrap(),
            big
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_unsafe_names_and_damage() {
        assert!(safe_path("OpenChroma.exe"));
        assert!(safe_path("licenses/pawnio-modules/README.txt"));
        for bad in ["", "../x", "a/../b", "/abs", "C:x", "a\\b", "a//b", "./a"] {
            assert!(!safe_path(bad), "{bad:?}");
        }
        assert!(parse(&pack(&[("../evil", b"x")])).is_err());
        let mut cut = pack(&[("a", b"abc")]);
        cut.pop();
        assert!(parse(&cut).is_err());
        let mut wrong = pack(&[("a", b"abc")]);
        wrong[0] = b'X';
        assert!(parse(&wrong).is_err());
        assert!(parse(&[]).unwrap().is_empty());
    }

    #[test]
    fn a_wrong_size_is_caught() {
        let mut p = pack(&[("a", b"abcdef")]);
        // Claim 7 bytes instead of 6.
        let at = 8 + 4 + 2 + 1;
        p[at..at + 4].copy_from_slice(&7u32.to_le_bytes());
        let e = parse(&p).unwrap();
        let dir = std::env::temp_dir().join(format!("oc-payload-size-{}", std::process::id()));
        assert!(extract(&e, &dir).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
