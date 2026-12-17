//! The community index (`docs/community-index.md`, ADR-022 item 5): where it lives, how
//! it is read, how item paths are checked and resolved, and how a download is verified
//! before it may enter the local library.
//!
//! Everything here treats the index and the downloads as hostile input.

use super::http::{is_https, sha256, split_https};
use crate::library::{self, EffectFile, Store, clean_line, valid_id};
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const FORMAT: &str = "openchroma.index";
/// Highest index version this build reads.
pub const VERSION: u32 = 1;
pub const MAX_INDEX_BYTES: usize = 1024 * 1024;
pub const MAX_ITEMS: usize = 500;
pub const MAX_PATH: usize = 200;
pub const MAX_DEPTH: usize = 8;
pub const MAX_LIBRARY_NAME: usize = 60;
pub const MAX_UPDATED: usize = 32;
pub const MAX_SUBMIT_URL_SETTING: usize = 1000;
pub const NEWER_INDEX: &str = "This library needs a newer OpenChroma";

/// Where the index lives: an `https://` address or a folder on the test hardware. Item paths are
/// resolved under `base` only.
#[derive(Clone, Debug, PartialEq)]
pub enum Location {
    Web { index: String, base: String },
    Folder { index: PathBuf, base: PathBuf },
}

impl Location {
    /// From the Settings field. Empty means the official library.
    pub fn from_setting(text: &str) -> Result<Location, String> {
        let text = text.trim();
        let text = if text.is_empty() {
            crate::settings::DEFAULT_COMMUNITY_INDEX
        } else {
            text
        };
        if is_https(text) {
            split_https(text)?;
            let index = if text.ends_with('/') {
                format!("{text}index.json")
            } else {
                text.to_string()
            };
            let base = index[..index.rfind('/').unwrap_or(index.len()) + 1].to_string();
            return Ok(Location::Web { index, base });
        }
        let lower = text.to_ascii_lowercase();
        if lower.starts_with("http://") {
            return Err("Only secure https:// library addresses are accepted".into());
        }
        if text.contains("://") || has_scheme(text) {
            return Err("Use an https:// address or a folder on the test hardware".into());
        }
        let path = Path::new(text);
        if !path.is_absolute() {
            return Err("Use an https:// address or the full path of a folder on the test hardware".into());
        }
        let is_file = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("json"));
        Ok(if is_file {
            Location::Folder {
                index: path.to_path_buf(),
                base: path.parent().unwrap_or(path).to_path_buf(),
            }
        } else {
            Location::Folder {
                index: path.join("index.json"),
                base: path.to_path_buf(),
            }
        })
    }

    /// What the transport fetches for the index.
    pub fn index_target(&self) -> String {
        match self {
            Location::Web { index, .. } => index.clone(),
            Location::Folder { index, .. } => index.display().to_string(),
        }
    }

    /// An item path, checked, under the index location.
    pub fn resolve(&self, rel: &str) -> Result<String, String> {
        check_path(rel)?;
        Ok(match self {
            Location::Web { base, .. } => format!("{base}{rel}"),
            Location::Folder { base, .. } => {
                let mut p = base.clone();
                for seg in rel.split('/') {
                    p.push(seg);
                }
                p.display().to_string()
            }
        })
    }

    pub fn is_web(&self) -> bool {
        matches!(self, Location::Web { .. })
    }

    /// Short form for the UI: the host name, or the folder.
    pub fn describe(&self) -> String {
        match self {
            Location::Web { index, .. } => split_https(index)
                .map(|(host, _, _)| host)
                .unwrap_or_default(),
            Location::Folder { base, .. } => base.display().to_string(),
        }
    }
}

/// `name:` at the start, as in `file:` or `javascript:`, but not a drive letter (`D:`).
fn has_scheme(text: &str) -> bool {
    match text.find(':') {
        Some(i) if i >= 2 => text[..i]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')),
        _ => false,
    }
}

const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];

/// Item path rules: relative, `/`-separated, plain ASCII letters, digits, `.`, `_` and
/// `-`; no empty, `.` or `..` segments; no scheme, drive letter, backslash, query or
/// leading slash; no Windows device names; at most 200 characters and 8 levels.
pub fn check_path(rel: &str) -> Result<(), String> {
    let refuse = |why: &str| Err(format!("The library lists an unsafe file path ({why})"));
    if rel.is_empty() {
        return refuse("empty");
    }
    if rel.len() > MAX_PATH {
        return refuse("too long");
    }
    if rel.starts_with(['/', '\\']) {
        return refuse("it starts with a slash");
    }
    if rel.contains(':') {
        return refuse("it names a scheme or drive");
    }
    if rel.contains('\\') {
        return refuse("it contains a backslash");
    }
    if !rel
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'/'))
    {
        return refuse("only letters, digits, '.', '_', '-' and '/' are allowed");
    }
    let segments: Vec<&str> = rel.split('/').collect();
    if segments.len() > MAX_DEPTH {
        return refuse("too many folders");
    }
    for seg in segments {
        if seg.is_empty() {
            return refuse("an empty folder name");
        }
        if seg == "." || seg == ".." {
            return refuse("it leaves its folder");
        }
        if seg.ends_with('.') {
            return refuse("a name ends with a dot");
        }
        let stem = seg.split('.').next().unwrap_or("").to_ascii_lowercase();
        let device = DEVICES.contains(&stem.as_str())
            || ((stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.len() == 4
                && stem.as_bytes()[3].is_ascii_digit());
        if device {
            return refuse("a reserved Windows name");
        }
    }
    Ok(())
}

/// A submit page address the app may open: `https://`, no user name, no fragment, no
/// spaces, at most 1,000 characters. A query (such as `?template=effect.md`) is kept.
pub fn valid_submit_url(text: &str) -> Option<String> {
    let text = text.trim();
    if text.len() > MAX_SUBMIT_URL_SETTING || !is_https(text) || text.contains('#') {
        return None;
    }
    let without_query = text.split('?').next().unwrap_or(text);
    split_https(without_query).ok()?;
    if !text.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    Some(text.to_string())
}

/// What an effect uses, as listed by the index (informational).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    Screen,
    Keys,
    Audio,
}

impl Need {
    fn from_text(s: &str) -> Option<Need> {
        match s.trim().to_ascii_lowercase().as_str() {
            "screen" => Some(Need::Screen),
            "keys" => Some(Need::Keys),
            "audio" => Some(Need::Audio),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Need::Screen => "Follows the screen",
            Need::Keys => "Reacts to typing",
            Need::Audio => "Follows music",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub author: String,
    pub description: String,
    pub tags: Vec<String>,
    pub revision: u32,
    pub format_version: u32,
    pub path: String,
    pub sha256: [u8; 32],
    pub size: usize,
    pub needs: Vec<Need>,
}

impl Item {
    /// Whether this build can read the effect at all.
    pub fn readable(&self) -> bool {
        self.format_version <= library::VERSION
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Index {
    pub name: String,
    pub updated: String,
    pub submit_url: Option<String>,
    pub items: Vec<Item>,
    /// Entries that were not shown (invalid, duplicate id or over the limit).
    pub skipped: usize,
}

fn one() -> u32 {
    1
}

/// Unknown fields are ignored: the index is only a listing, and every effect is checked
/// in full (ADR-021) when it is downloaded.
#[derive(Deserialize)]
struct RawItem {
    id: String,
    name: String,
    #[serde(default)]
    author: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default = "one")]
    revision: u32,
    #[serde(default = "one")]
    format_version: u32,
    path: String,
    sha256: String,
    size: u64,
    #[serde(default)]
    needs: Vec<String>,
}

fn limit(text: &str, max: usize) -> String {
    clean_line(text)
        .chars()
        .take(max)
        .collect::<String>()
        .trim_end()
        .to_string()
}

fn parse_hash(text: &str) -> Option<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn item(raw: RawItem) -> Option<Item> {
    if !valid_id(&raw.id) || check_path(&raw.path).is_err() {
        return None;
    }
    let name = limit(&raw.name, library::MAX_NAME);
    if name.is_empty() {
        return None;
    }
    let size = usize::try_from(raw.size).ok()?;
    if size == 0 || size > library::MAX_FILE_BYTES {
        return None;
    }
    let mut needs = Vec::new();
    for n in raw.needs.iter().take(16).filter_map(|n| Need::from_text(n)) {
        if !needs.contains(&n) {
            needs.push(n);
        }
    }
    Some(Item {
        id: raw.id,
        name,
        author: limit(&raw.author, library::MAX_NAME),
        description: limit(&raw.description, library::MAX_DESCRIPTION),
        tags: raw
            .tags
            .iter()
            .map(|t| limit(t, library::MAX_TAG))
            .filter(|t| !t.is_empty())
            .take(library::MAX_TAGS)
            .collect(),
        revision: raw.revision.max(1),
        format_version: raw.format_version.max(1),
        path: raw.path,
        sha256: parse_hash(&raw.sha256)?,
        size,
        needs,
    })
}

/// Reads an index from untrusted bytes. Format and version are checked first; bad
/// entries are skipped and counted, never fatal.
pub fn parse(bytes: &[u8]) -> Result<Index, String> {
    if bytes.len() > MAX_INDEX_BYTES {
        return Err("The library list is larger than 1 MiB, so it was refused".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "The library list is not UTF-8 text")?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "The library list is not valid JSON".to_string())?;
    let obj = value
        .as_object()
        .ok_or("This is not an OpenChroma community library")?;
    if obj.get("format").and_then(|v| v.as_str()) != Some(FORMAT) {
        return Err("This is not an OpenChroma community library".into());
    }
    match obj.get("version").and_then(|v| v.as_u64()) {
        Some(v) if v > u64::from(VERSION) => return Err(NEWER_INDEX.into()),
        Some(v) if v >= 1 => {}
        _ => return Err("The library list has no valid version".into()),
    }
    let text_field = |key: &str, max: usize| {
        obj.get(key)
            .and_then(|v| v.as_str())
            .map(|s| limit(s, max))
            .unwrap_or_default()
    };
    let mut name = text_field("name", MAX_LIBRARY_NAME);
    if name.is_empty() {
        name = "Community library".into();
    }
    let updated = text_field("updated", MAX_UPDATED);
    let submit_url = obj
        .get("submit_url")
        .and_then(|v| v.as_str())
        .and_then(valid_submit_url);
    let entries = obj
        .get("items")
        .and_then(|v| v.as_array())
        .ok_or("The library list has no items")?;
    let mut items: Vec<Item> = Vec::new();
    let mut skipped = entries.len().saturating_sub(MAX_ITEMS);
    for entry in entries.iter().take(MAX_ITEMS) {
        match serde_json::from_value::<RawItem>(entry.clone())
            .ok()
            .and_then(item)
        {
            Some(it) if !items.iter().any(|i| i.id == it.id) => items.push(it),
            _ => skipped += 1,
        }
    }
    Ok(Index {
        name,
        updated,
        submit_url,
        items,
        skipped,
    })
}

/// A download is accepted only if its size and SHA-256 match the index, it passes the
/// library's full validation, and its id is the one the index promised.
pub fn verify(item: &Item, bytes: &[u8]) -> Result<EffectFile, String> {
    if bytes.len() != item.size {
        return Err(format!(
            "\"{}\" was refused: the download is not the size the library lists",
            item.name
        ));
    }
    if sha256(bytes)? != item.sha256 {
        return Err(format!(
            "\"{}\" was refused: the download does not match the library's checksum",
            item.name
        ));
    }
    let file = library::parse(bytes).map_err(|e| format!("\"{}\" was refused: {e}", item.name))?;
    if file.id != item.id {
        return Err(format!(
            "\"{}\" was refused: the effect inside has a different id",
            item.name
        ));
    }
    Ok(file)
}

/// What saving a download did.
#[derive(Clone, Debug, PartialEq)]
pub enum Saved {
    Added(EffectFile),
    Updated(EffectFile),
    /// The same id is in the library at the same or a higher revision.
    AlreadyHave(EffectFile),
}

/// Saves a verified download. An effect with the same id is replaced only by a higher
/// revision.
pub fn save_download(store: &Store, file: EffectFile) -> Result<Saved, String> {
    match store.read(&file.id) {
        Ok(old) if file.revision <= old.revision => Ok(Saved::AlreadyHave(old)),
        Ok(_) => store.save(file).map(Saved::Updated),
        Err(_) => store.save(file).map(Saved::Added),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn fixture_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("scripts")
            .join("fixtures")
            .join("community")
    }

    #[test]
    fn index_rejects_traversal_and_schemes() {
        for bad in [
            "",
            "..",
            "../x.ocfx.json",
            "effects/../../x.ocfx.json",
            "effects/./x.ocfx.json",
            "/etc/passwd",
            "\\\\server\\share\\x.json",
            "\\x.json",
            "effects\\x.json",
            "C:/Windows/win.ini",
            "C:x.json",
            "https://evil.example/x.json",
            "file:///C:/x.json",
            "javascript:alert(1)",
            "effects//x.json",
            "effects/",
            "x.json?a=1",
            "x.json#frag",
            "x%2e%2e/y.json",
            "effects/con.json",
            "effects/LPT1.ocfx.json",
            "effects/x.",
            "a b.json",
            "a/b/c/d/e/f/g/h/i.json",
        ] {
            assert!(check_path(bad).is_err(), "{bad:?}");
        }
        for good in [
            "x.ocfx.json",
            "effects/night-sky.ocfx.json",
            "a/b_c/d-1.json",
        ] {
            assert!(check_path(good).is_ok(), "{good}");
        }
        // Resolution stays under the index location.
        let web = Location::from_setting("https://example.com/lib/index.json").unwrap();
        assert_eq!(
            web.resolve("effects/a.ocfx.json").unwrap(),
            "https://example.com/lib/effects/a.ocfx.json"
        );
        assert!(web.resolve("../a.ocfx.json").is_err());
        assert!(web.resolve("https://other.example/a.json").is_err());
        let dir = Location::from_setting("https://example.com/lib/").unwrap();
        assert_eq!(dir.index_target(), "https://example.com/lib/index.json");
        let folder = Location::from_setting("D:\\Library").unwrap();
        assert_eq!(
            folder.resolve("effects/a.ocfx.json").unwrap(),
            "D:\\Library\\effects\\a.ocfx.json"
        );
        assert_eq!(folder.index_target(), "D:\\Library\\index.json");
        let file = Location::from_setting("D:\\Library\\list.json").unwrap();
        assert_eq!(file.resolve("a.json").unwrap(), "D:\\Library\\a.json");
        // The location itself: https or an absolute folder only.
        for bad in [
            "http://example.com/index.json",
            "ftp://example.com/index.json",
            "file:///D:/Library",
            "javascript:alert(1)",
            "relative\\folder",
            "https://user:pw@example.com/index.json",
            "https://example.com/index.json?x=1",
        ] {
            assert!(Location::from_setting(bad).is_err(), "{bad}");
        }
        // Empty is the official library.
        assert!(Location::from_setting("  ").unwrap().is_web());
        // Entries with unsafe paths never make it into the list.
        let mut v = fixture_index();
        v["items"][0]["path"] = "../../secret.json".into();
        v["items"][1]["path"] = "https://evil.example/x.json".into();
        let index = parse(v.to_string().as_bytes()).unwrap();
        assert_eq!((index.items.len(), index.skipped), (1, 2));
    }

    fn fixture_index() -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(fixture_dir().join("index.json")).unwrap()).unwrap()
    }

    #[test]
    fn index_format_version_and_limits() {
        let mut v = fixture_index();
        v["version"] = 2.into();
        assert_eq!(parse(v.to_string().as_bytes()).unwrap_err(), NEWER_INDEX);
        let mut v = fixture_index();
        v["format"] = "openchroma.effect".into();
        assert!(parse(v.to_string().as_bytes()).is_err());
        let mut v = fixture_index();
        v.as_object_mut().unwrap().remove("items");
        assert!(parse(v.to_string().as_bytes()).is_err());
        assert!(
            parse(&vec![b' '; MAX_INDEX_BYTES + 1])
                .unwrap_err()
                .contains("1 MiB")
        );
        // Text is cleaned and limited; bad ids, hashes and sizes are skipped; duplicates too.
        let mut v = fixture_index();
        v["name"] = format!("Lib\u{202e}rary {}", "x".repeat(100)).into();
        v["items"][0]["name"] = format!("A\nB {}", "y".repeat(100)).into();
        v["items"][0]["tags"] =
            serde_json::json!(["a", "", "b", "c", "d", "e", "f", "g", "h", "i"]);
        v["items"][0]["needs"] = serde_json::json!(["audio", "AUDIO", "shader", "keys"]);
        v["items"][1]["sha256"] = "zz".into();
        v["items"][2]["id"] = v["items"][0]["id"].clone();
        let index = parse(v.to_string().as_bytes()).unwrap();
        assert_eq!(index.skipped, 2);
        assert!(index.name.starts_with("Library ") && index.name.chars().count() <= 60);
        let it = &index.items[0];
        assert!(it.name.starts_with("A B ") && it.name.chars().count() <= 48);
        assert_eq!(it.tags.len(), 8);
        assert_eq!(it.needs, vec![Need::Audio, Need::Keys]);
        // More than 500 entries: the rest are counted as skipped.
        let mut v = fixture_index();
        let first = v["items"][0].clone();
        let many: Vec<serde_json::Value> = (0..MAX_ITEMS + 20)
            .map(|i| {
                let mut e = first.clone();
                e["id"] = format!("fx-{i}").into();
                e
            })
            .collect();
        v["items"] = many.into();
        let index = parse(v.to_string().as_bytes()).unwrap();
        assert_eq!((index.items.len(), index.skipped), (MAX_ITEMS, 20));
        // A non-https submit page is dropped.
        let mut v = fixture_index();
        v["submit_url"] = "http://example.com/new".into();
        assert_eq!(parse(v.to_string().as_bytes()).unwrap().submit_url, None);
    }

    #[test]
    fn size_or_hash_mismatch_is_refused() {
        let dir = fixture_dir();
        let index = parse(&std::fs::read(dir.join("index.json")).unwrap()).unwrap();
        let item = &index.items[0];
        let bytes = std::fs::read(dir.join(&item.path)).unwrap();
        assert!(verify(item, &bytes).is_ok());
        // One byte more, one byte less.
        let mut longer = bytes.clone();
        longer.push(b' ');
        assert!(verify(item, &longer).unwrap_err().contains("size"));
        assert!(
            verify(item, &bytes[..bytes.len() - 1])
                .unwrap_err()
                .contains("size")
        );
        // Same size, one byte changed.
        let mut changed = bytes.clone();
        let at = changed.iter().position(|&b| b == b'1').unwrap();
        changed[at] = b'2';
        assert!(verify(item, &changed).unwrap_err().contains("checksum"));
        // Size and hash match but the content is not a valid effect.
        let junk = b"{\"format\":\"openchroma.effect\",\"version\":1}".to_vec();
        let mut fake = item.clone();
        fake.size = junk.len();
        fake.sha256 = sha256(&junk).unwrap();
        assert!(verify(&fake, &junk).is_err());
        // A valid effect under a different id than the index promised.
        let mut other = item.clone();
        other.id = "something-else".into();
        assert!(verify(&other, &bytes).unwrap_err().contains("id"));
    }

    /// Checks a whole library folder with the app's own rules before it is published:
    /// `OPENCHROMA_LIBRARY_DIR=<folder> cargo test -p chroma-studio -- --ignored library_folder_is_valid`
    #[test]
    #[ignore = "needs OPENCHROMA_LIBRARY_DIR"]
    fn library_folder_is_valid() {
        use crate::community::http::{Fetch, Folder};
        let dir = std::env::var("OPENCHROMA_LIBRARY_DIR").expect("OPENCHROMA_LIBRARY_DIR");
        let loc = Location::from_setting(&dir).unwrap();
        let index = parse(&Folder.get(&loc.index_target(), MAX_INDEX_BYTES).unwrap()).unwrap();
        assert_eq!(index.skipped, 0, "entries left out as not valid");
        assert!(!index.items.is_empty());
        for item in &index.items {
            let bytes = Folder
                .get(&loc.resolve(&item.path).unwrap(), library::MAX_FILE_BYTES)
                .unwrap();
            let file = verify(item, &bytes).unwrap_or_else(|e| panic!("{}: {e}", item.id));
            assert_eq!(file.revision, item.revision, "{}", item.id);
        }
        println!("{} effects valid", index.items.len());
    }

    #[test]
    fn fixture_index_round_trip() {
        use crate::community::http::{Fetch, Folder};
        let dir = fixture_dir();
        let loc = Location::from_setting(dir.to_str().unwrap()).unwrap();
        let index = parse(&Folder.get(&loc.index_target(), MAX_INDEX_BYTES).unwrap()).unwrap();
        assert_eq!(index.items.len(), 3);
        assert_eq!(index.skipped, 0);
        assert!(index.submit_url.as_deref().unwrap().starts_with("https://"));
        let tmp = std::env::temp_dir().join(format!(
            "openchroma-test-community-{}-{}",
            std::process::id(),
            chroma_core::now_ms()
        ));
        let store = Store::new(tmp.join("library"));
        for item in &index.items {
            let target = loc.resolve(&item.path).unwrap();
            let bytes = Folder.get(&target, library::MAX_FILE_BYTES).unwrap();
            assert_eq!(
                super::super::http::hex(&sha256(&bytes).unwrap()),
                super::super::http::hex(&item.sha256)
            );
            let file = verify(item, &bytes).unwrap();
            assert_eq!(file.revision, item.revision, "{}", item.id);
            assert!(matches!(
                save_download(&store, file.clone()).unwrap(),
                Saved::Added(_)
            ));
            // Getting it again changes nothing.
            assert!(matches!(
                save_download(&store, file.clone()).unwrap(),
                Saved::AlreadyHave(_)
            ));
            // A higher revision updates it.
            let mut newer = file;
            newer.revision += 1;
            match save_download(&store, newer).unwrap() {
                Saved::Updated(f) => assert_eq!(f.revision, item.revision + 1),
                other => panic!("{other:?}"),
            }
        }
        let (items, skipped) = store.list();
        assert_eq!((items.len(), skipped), (3, 0));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
