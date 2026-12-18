//! Atomic settings persistence. The studio and the agent write (always under the
//! `settings` lock, [`with_settings_lock`]); the engine only reads.

use crate::Config;
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_BYTES: u64 = 1 << 20;
const FILE: &str = "settings.json";

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// State folder: `OPENCHROMA_HOME`, else `state` beside the executable when writable
/// (portable install), else `%LOCALAPPDATA%\OpenChroma`. Resolved once per process.
pub fn home() -> PathBuf {
    HOME.get_or_init(find_home).clone()
}

static HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Pins the state folder before anything reads it (`--home <dir>`): an elevated engine
/// or helper started from a folder only admins can write would otherwise pick a
/// different folder than the studio. Returns false if the folder was already resolved
/// differently or cannot be created.
pub fn set_home(dir: PathBuf) -> bool {
    if fs::create_dir_all(&dir).is_err() {
        return false;
    }
    HOME.get_or_init(|| dir.clone()) == &dir
}

fn find_home() -> PathBuf {
    if let Some(dir) = std::env::var_os("OPENCHROMA_HOME") {
        return PathBuf::from(dir);
    }
    if let Ok(exe) = std::env::current_exe()
        && !under_program_files(&exe)
    {
        let dir = exe.with_file_name("state");
        if fs::create_dir_all(&dir).is_ok() {
            let probe = dir.join(".write-test");
            if fs::write(&probe, []).is_ok() {
                let _ = fs::remove_file(probe);
                return dir;
            }
        }
    }
    std::env::var_os("LOCALAPPDATA")
        .map(|base| PathBuf::from(base).join("OpenChroma"))
        .unwrap_or_else(|| PathBuf::from("state"))
}

/// Installed copies (Program Files) keep settings per user in `%LOCALAPPDATA%`, also
/// when a process there runs with administrator rights and could write next to itself.
fn under_program_files(exe: &std::path::Path) -> bool {
    let roots: Vec<String> = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(|v| std::env::var(v).ok())
        .collect();
    inside_any(&exe.to_string_lossy(), &roots)
}

fn inside_any(path: &str, roots: &[String]) -> bool {
    let path = path.to_lowercase();
    roots.iter().filter(|r| !r.is_empty()).any(|r| {
        let root = r.trim_end_matches('\\').to_lowercase() + "\\";
        path.starts_with(&root)
    })
}

fn decode(bytes: &[u8]) -> Result<Config, String> {
    let cfg: Config =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid settings: {e}"))?;
    if cfg.schema > crate::SCHEMA {
        return Err("These settings were saved by a newer OpenChroma".into());
    }
    cfg.app.validate()?;
    cfg.validate_device_names()?;
    cfg.validate_gradients()?;
    cfg.scene.validate()?;
    for scene in cfg.profiles.values() {
        scene.validate()?;
    }
    Ok(cfg)
}

/// Retries briefly on sharing violations (antivirus, backup tools, the other process).
fn retry<T>(mut op: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut delay = 10;
    loop {
        match op() {
            Err(e) if delay <= 160 && matches!(e.raw_os_error(), Some(32 | 33 | 5)) => {
                thread::sleep(Duration::from_millis(delay));
                delay *= 2;
            }
            other => return other,
        }
    }
}

/// Why settings could not be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadError {
    /// The file exists but could not be read (locked, permissions). It may be fine.
    Unreadable(String),
    /// The file was read but is not valid settings.
    Invalid(String),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Unreadable(e) | LoadError::Invalid(e) => f.write_str(e),
        }
    }
}

pub fn load() -> Result<Config, LoadError> {
    load_from(&home())
}

pub fn load_from(dir: &std::path::Path) -> Result<Config, LoadError> {
    let path = dir.join(FILE);
    match retry(|| fs::metadata(&path)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(LoadError::Unreadable(e.to_string())),
        Ok(m) if m.len() > MAX_BYTES => {
            return Err(LoadError::Invalid("Settings exceed 1 MiB".into()));
        }
        Ok(_) => {}
    }
    let bytes = retry(|| fs::read(&path)).map_err(|e| LoadError::Unreadable(e.to_string()))?;
    decode(&bytes).map_err(LoadError::Invalid)
}

pub fn save(cfg: &mut Config) -> Result<(), String> {
    save_to(&home(), cfg)
}

/// Writes atomically (temp file + rename) and bumps the revision on success.
pub fn save_to(dir: &std::path::Path, cfg: &mut Config) -> Result<(), String> {
    let mut next = cfg.clone();
    next.schema = crate::SCHEMA;
    next.revision = now_ms().max(cfg.revision.saturating_add(1));
    let bytes = serde_json::to_vec_pretty(&next).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Settings exceed 1 MiB".into());
    }
    decode(&bytes)?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let to = dir.join(FILE);
    keep_v2_copy(dir, &to);
    let temp = dir.join(format!("settings-{}.tmp", std::process::id()));
    let result = (|| -> io::Result<()> {
        let mut file = fs::File::create(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        // std::fs::rename uses MoveFileExW(MOVEFILE_REPLACE_EXISTING) on Windows.
        retry(|| fs::rename(&temp, &to))
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(temp);
        return Err(e.to_string());
    }
    *cfg = next;
    Ok(())
}

/// Before the first schema-3 save, keeps the 0.2.0 file as `settings.v2.json` so an
/// older build can still be run against it.
fn keep_v2_copy(dir: &std::path::Path, current: &std::path::Path) {
    let copy = dir.join("settings.v2.json");
    if copy.exists() {
        return;
    }
    let Ok(bytes) = fs::read(current) else {
        return;
    };
    let schema = serde_json::from_slice::<serde_json::Value>(&bytes)
        .ok()
        .and_then(|v| v.get("schema")?.as_u64());
    if matches!(schema, Some(s) if s < 3) {
        let _ = fs::write(copy, bytes);
    }
}

/// Load-modify-save under the cross-process `settings` lock (ADR-016): the studio and
/// the agent both write, and neither may lose the other's change. `change` returns
/// whether it changed anything; nothing is written otherwise. Returns the saved (or
/// unchanged) settings.
pub fn with_settings_lock(
    dir: &std::path::Path,
    change: impl FnOnce(&mut Config) -> bool,
) -> Result<Config, String> {
    let lock = crate::bus::Lock::open("settings").map_err(|e| e.to_string())?;
    let _held = lock.acquire(5000).map_err(|e| e.to_string())?;
    let mut cfg = load_from(dir).map_err(|e| e.to_string())?;
    if change(&mut cfg) {
        save_to(dir, &mut cfg)?;
    }
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema2_loads_and_saves_as_schema3() {
        let dir = std::env::temp_dir().join(format!("openchroma-v2-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let v2 = br#"{"schema":2,"enabled":true,"scene":{"effect":"Aurora","brightness":0.5},"profiles":{},"active_profile":"","revision":3}"#;
        fs::write(dir.join(FILE), v2).unwrap();
        let mut cfg = load_from(&dir).unwrap();
        assert_eq!(cfg.scene.effect, crate::Effect::Aurora);
        assert!(
            cfg.app.tray_icon && !cfg.app.community_enabled,
            "defaults fill in"
        );
        save_to(&dir, &mut cfg).unwrap();
        assert_eq!(cfg.schema, 3);
        assert_eq!(fs::read(dir.join("settings.v2.json")).unwrap(), v2);
        assert!(
            decode(br#"{"schema":4}"#).is_err(),
            "newer files are refused"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn device_names_are_validated_and_saved_only_when_set() {
        let mut cfg = Config::default();
        assert!(
            cfg.set_device_name("kb", &"x".repeat(49)).is_err(),
            "too long"
        );
        assert!(
            cfg.set_device_name("kb", "Desk\nkeyboard").is_err(),
            "line break"
        );
        assert!(cfg.set_device_name("kb", "Desk\tkeyboard").is_err(), "tab");
        assert!(
            cfg.set_device_name("kb", "\u{7}bell").is_err(),
            "control char"
        );
        assert!(cfg.device_names.is_empty(), "refused names are not stored");
        assert!(
            cfg.set_device_name("kb", &"é".repeat(48)).unwrap(),
            "48 characters"
        );
        assert!(crate::check_device_name("Left speaker · desk").is_ok());

        let plain = serde_json::to_string(&Config::default()).unwrap();
        assert!(
            !plain.contains("device_names"),
            "empty names are not written"
        );
        let bytes = serde_json::to_vec(&cfg).unwrap();
        assert_eq!(decode(&bytes).unwrap().device_names, cfg.device_names);
        let long = format!(r#"{{"device_names":{{"kb":"{}"}}}}"#, "y".repeat(49));
        assert!(
            decode(long.as_bytes()).is_err(),
            "a hand-edited long name is refused"
        );
        assert!(decode(br#"{"device_names":{"kb":"a\u0000b"}}"#).is_err());
    }

    #[test]
    fn settings_lock_serialises_two_writers() {
        let dir = std::env::temp_dir().join(format!("openchroma-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let dir = dir.clone();
                std::thread::spawn(move || {
                    for _ in 0..10 {
                        with_settings_lock(&dir, |cfg| {
                            cfg.app.idle_minutes += 1;
                            true
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(
            load_from(&dir).unwrap().app.idle_minutes,
            20,
            "no lost update"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn round_trip_malformed_and_missing_are_distinct() {
        let dir = std::env::temp_dir().join(format!("openchroma-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(load_from(&dir).unwrap(), Config::default());
        let mut cfg = Config::default();
        cfg.scene.brightness = 0.4;
        save_to(&dir, &mut cfg).unwrap();
        assert!(cfg.revision > 0);
        assert_eq!(load_from(&dir).unwrap(), cfg);
        fs::write(dir.join(FILE), b"{").unwrap();
        assert!(matches!(load_from(&dir), Err(LoadError::Invalid(_))));
        assert!(decode(br#"{"scene":{"brightness":7.0}}"#).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod fixture_tests {
    #[test]
    fn program_files_copies_never_use_a_state_folder_beside_them() {
        let roots = vec![r"C:\Program Files".to_string(), String::new()];
        assert!(super::inside_any(
            r"C:\Program Files\OpenChroma\OpenChroma.exe",
            &roots
        ));
        assert!(super::inside_any(
            r"c:\program files\openchroma\x.exe",
            &roots
        ));
        assert!(!super::inside_any(r"C:\Program Files2\x.exe", &roots));
        assert!(!super::inside_any(
            r"D:\Apps\OpenChroma\OpenChroma.exe",
            &roots
        ));
    }

    /// `scripts/fixtures/stress` is the worst-case scene `measure.ps1` runs (ADR-026).
    #[test]
    fn stress_fixture_is_a_valid_eight_layer_scene() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/fixtures/stress");
        let cfg = super::load_from(&dir).expect("fixture loads");
        assert_eq!(cfg.scene.effect, crate::Effect::Custom);
        let def = cfg.scene.custom.as_ref().expect("custom layers");
        assert_eq!(def.layers.len(), crate::effect::MAX_LAYERS);
        def.validate().expect("valid");
        let n = def.needs();
        assert!(n.clock && n.keys && !n.screen && !n.audio);
    }
}
