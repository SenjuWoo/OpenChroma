//! The local library folder: `<state>/library/<id>.ocfx.json`, at most 500 items,
//! written atomically (temp file and rename).

use super::{Defaults, EffectFile, MAX_FILE_BYTES, parse, to_json, valid_id};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub const MAX_ITEMS: usize = 500;
pub const EXT: &str = ".ocfx.json";

pub struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(dir: PathBuf) -> Store {
        Store { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The file for `id`. The id is checked here, and it is the only input a path is
    /// ever built from.
    pub fn path_for(&self, id: &str) -> Result<PathBuf, String> {
        if !valid_id(id) {
            return Err("Not a valid effect id".into());
        }
        Ok(self.dir.join(format!("{id}{EXT}")))
    }

    fn file_names(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(EXT))
            .take(MAX_ITEMS * 2)
            .collect()
    }

    /// Every readable item, by name. The count of files that were skipped (damaged,
    /// too large, or not matching their file name) comes second.
    pub fn list(&self) -> (Vec<EffectFile>, usize) {
        let mut items = Vec::new();
        let mut skipped = 0;
        for name in self.file_names() {
            let id = &name[..name.len() - EXT.len()];
            match self.read(id) {
                Ok(f) => items.push(f),
                Err(_) => skipped += 1,
            }
        }
        items.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.cmp(&b.id))
        });
        (items, skipped)
    }

    /// Reads one item; its `id` must match the file name.
    pub fn read(&self, id: &str) -> Result<EffectFile, String> {
        let path = self.path_for(id)?;
        let meta = fs::metadata(&path).map_err(|e| e.to_string())?;
        if meta.len() > MAX_FILE_BYTES as u64 {
            return Err("The effect is larger than 64 KiB".into());
        }
        let bytes = fs::read(&path).map_err(|e| e.to_string())?;
        let file = parse(&bytes)?;
        if file.id != id {
            return Err("The effect id does not match its file name".into());
        }
        Ok(file)
    }

    /// Saves an item. An existing id is replaced and its revision bumped; a new one
    /// needs room under the 500-item limit.
    pub fn save(&self, mut file: EffectFile) -> Result<EffectFile, String> {
        let path = self.path_for(&file.id)?;
        match self.read(&file.id) {
            Ok(old) => file.revision = file.revision.max(old.revision.saturating_add(1)),
            Err(_) => {
                if !path.exists() && self.file_names().len() >= MAX_ITEMS {
                    return Err(format!(
                        "Your library is full ({MAX_ITEMS} effects). Delete some to make room."
                    ));
                }
                file.revision = file.revision.max(1);
            }
        }
        let json = to_json(&file);
        // What is written must read back exactly as it would from a stranger.
        let checked = parse(json.as_bytes())?;
        write_atomic(&self.dir, &path, json.as_bytes())?;
        Ok(checked)
    }

    /// Changes the display name only; the id (and file name) stay.
    pub fn rename(&self, id: &str, name: &str) -> Result<EffectFile, String> {
        let mut file = self.read(id)?;
        let name = super::clean_line(name);
        if name.is_empty() {
            return Err("The name can't be empty".into());
        }
        if name.chars().count() > super::MAX_NAME {
            return Err(format!("Names are at most {} characters", super::MAX_NAME));
        }
        file.name = name;
        self.save(file)
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let path = self.path_for(id)?;
        fs::remove_file(path).map_err(|e| e.to_string())
    }
}

/// Temp file in the same folder, flushed, then renamed over the target.
pub fn write_atomic(dir: &Path, path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Bad file name")?;
    let temp = dir.join(format!("{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut f = fs::File::create(&temp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&temp, path)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&temp);
        return Err(e.to_string());
    }
    Ok(())
}

/// A few sample effects for demo mode (only into an empty folder).
pub fn seed_demo(store: &Store) {
    use chroma_core::effect::{
        AudioMode, Axis, Blend, EffectDef, Layer, Paint, Shape, Source, Stop, Wrap,
    };
    if !store.file_names().is_empty() {
        return;
    }
    let layer = |source, blend, opacity| Layer {
        source,
        blend,
        opacity,
        drive: None,
        kinds: Vec::new(),
    };
    let stops = |a: Paint, b: Paint, c: Paint| {
        vec![
            Stop { at: 0.0, color: a },
            Stop { at: 0.5, color: b },
            Stop { at: 1.0, color: c },
        ]
    };
    let samples = [
        (
            "Sunset drift",
            "OpenChroma",
            vec!["warm", "calm"],
            Defaults {
                color: [255, 120, 40],
                accent: [200, 40, 140],
                speed: 0.6,
            },
            EffectDef {
                layers: vec![layer(
                    Source::Gradient {
                        stops: stops(Paint::Primary, Paint::Accent, Paint::Rgb([40, 20, 90])),
                        shape: Shape::Linear,
                        angle: 20.0,
                        scale: 1.0,
                        scroll: 0.15,
                        wrap: Wrap::Mirror,
                    },
                    Blend::Normal,
                    1.0,
                )],
            },
        ),
        (
            "Deep sea stars",
            "OpenChroma",
            vec!["stars", "blue"],
            Defaults {
                color: [140, 240, 255],
                accent: [10, 40, 120],
                speed: 1.0,
            },
            EffectDef {
                layers: vec![
                    layer(
                        Source::Noise {
                            stops: stops(Paint::Accent, Paint::Rgb([0, 90, 140]), Paint::Accent),
                            scale: 3.0,
                            speed: 0.6,
                        },
                        Blend::Normal,
                        1.0,
                    ),
                    layer(
                        Source::Sparkle {
                            color: Paint::Primary,
                            background: Paint::Rgb([0, 0, 0]),
                            density: 0.3,
                            rate: 0.8,
                            gradient: None,
                        },
                        Blend::Lighten,
                        1.0,
                    ),
                ],
            },
        ),
        (
            "Neon pulse",
            "",
            vec!["music"],
            Defaults {
                color: [255, 60, 200],
                accent: [60, 200, 255],
                speed: 1.0,
            },
            EffectDef {
                layers: vec![
                    layer(
                        Source::Wave {
                            a: Paint::Primary,
                            b: Paint::Accent,
                            scale: 1.5,
                            period: 4.0,
                        },
                        Blend::Normal,
                        0.6,
                    ),
                    layer(
                        Source::Audio {
                            mode: AudioMode::Bars,
                            axis: Axis::X,
                            color: Paint::Rgb([255, 255, 255]),
                            accent: Paint::Accent,
                            background: Paint::Rgb([0, 0, 0]),
                            sensitivity: 1.2,
                            gradient: None,
                        },
                        Blend::Screen,
                        0.8,
                    ),
                ],
            },
        ),
    ];
    for (name, author, tags, defaults, def) in samples {
        let mut f = EffectFile::new(name, def, defaults);
        f.author = author.into();
        f.tags = tags.into_iter().map(String::from).collect();
        let _ = store.save(f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{EffectFile, slug};
    use chroma_core::{Effect, effect::builtin};

    /// A fresh folder under the system temp dir, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> TempDir {
            let dir = std::env::temp_dir().join(format!(
                "openchroma-test-{tag}-{}-{}",
                std::process::id(),
                chroma_core::now_ms()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn item(name: &str) -> EffectFile {
        EffectFile::new(name, builtin(Effect::Ripple).unwrap(), Defaults::default())
    }

    #[test]
    fn store_round_trip() {
        let tmp = TempDir::new("round");
        let store = Store::new(tmp.0.join("library"));
        assert_eq!(
            store.list().0.len(),
            0,
            "a missing folder is an empty library"
        );
        let saved = store.save(item("Rain on glass")).unwrap();
        assert_eq!(saved.id, "rain-on-glass");
        assert_eq!(saved.revision, 1);
        assert!(tmp.0.join("library/rain-on-glass.ocfx.json").is_file());
        let (items, skipped) = store.list();
        assert_eq!((items.len(), skipped), (1, 0));
        assert_eq!(items[0], saved);
        // Saving the same id again bumps the revision.
        let again = store.save(item("Rain on glass")).unwrap();
        assert_eq!(again.revision, 2);
        // Rename keeps the id and file name.
        let renamed = store.rename("rain-on-glass", "Drizzle").unwrap();
        assert_eq!(
            (renamed.id.as_str(), renamed.name.as_str()),
            ("rain-on-glass", "Drizzle")
        );
        assert_eq!(renamed.revision, 3);
        assert!(store.rename("rain-on-glass", "   ").is_err());
        let (items, _) = store.list();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Drizzle");
        // No temp files are left behind.
        let names: Vec<_> = fs::read_dir(store.dir())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        // Damaged files are skipped, not fatal.
        fs::write(store.dir().join("broken.ocfx.json"), b"{nope").unwrap();
        // A file whose id differs from its name is skipped too.
        let mut other = item("Other");
        other.id = "other".into();
        fs::write(store.dir().join("mismatch.ocfx.json"), to_json(&other)).unwrap();
        let (items, skipped) = store.list();
        assert_eq!((items.len(), skipped), (1, 2));
        store.delete("rain-on-glass").unwrap();
        assert_eq!(store.list().0.len(), 0);
        assert!(store.delete("rain-on-glass").is_err());
    }

    #[test]
    fn id_is_the_only_path_input() {
        let tmp = TempDir::new("paths");
        let store = Store::new(tmp.0.join("library"));
        for bad in [
            "../escape",
            "..",
            "a/b",
            "a\\b",
            "C:",
            "x.json",
            "",
            "nul",
            "lpt1",
            "Upper",
        ] {
            assert!(store.path_for(bad).is_err(), "{bad}");
            assert!(store.read(bad).is_err());
            assert!(store.delete(bad).is_err());
            assert!(store.rename(bad, "x").is_err());
            let mut f = item("x");
            f.id = bad.into();
            assert!(store.save(f).is_err(), "{bad}");
        }
        // Names never reach the file system: hostile names still land in the folder.
        for name in [
            "../../evil",
            "..\\..\\evil",
            "C:\\Windows\\x",
            "nul",
            "a:b*c?",
        ] {
            let saved = store.save(item(name)).unwrap();
            assert_eq!(saved.id, slug(name));
            let path = store.path_for(&saved.id).unwrap();
            assert_eq!(path.parent(), Some(store.dir()));
            assert!(path.is_file());
        }
        // Nothing was written outside the library folder.
        let outside: Vec<_> = fs::read_dir(&tmp.0)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(outside, vec![std::ffi::OsString::from("library")]);
    }

    #[test]
    fn limit_of_500_items() {
        let tmp = TempDir::new("limit");
        let store = Store::new(tmp.0.clone());
        let json = to_json(&item("x"));
        // Fill the folder directly (fast), with valid files.
        for i in 0..MAX_ITEMS {
            let id = format!("fx-{i}");
            let body = json.replacen("\"id\": \"x\"", &format!("\"id\": \"{id}\""), 1);
            fs::write(store.path_for(&id).unwrap(), body).unwrap();
        }
        assert_eq!(store.list().0.len(), MAX_ITEMS);
        let err = store.save(item("One more")).unwrap_err();
        assert!(err.contains("full"), "{err}");
        // Updating an existing item still works when full.
        let mut existing = item("x");
        existing.id = "fx-7".into();
        assert_eq!(store.save(existing).unwrap().revision, 2);
        // After a delete there is room again.
        store.delete("fx-0").unwrap();
        assert!(store.save(item("One more")).is_ok());
    }

    #[test]
    fn demo_seed_is_valid() {
        let tmp = TempDir::new("seed");
        let store = Store::new(tmp.0.clone());
        seed_demo(&store);
        let (items, skipped) = store.list();
        assert_eq!((items.len(), skipped), (3, 0));
        // Seeding never adds to a folder that has items.
        seed_demo(&store);
        assert_eq!(store.list().0.len(), 3);
    }
}
