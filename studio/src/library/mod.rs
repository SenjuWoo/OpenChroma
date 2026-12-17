//! My library: effect files, share codes and the local store (ADR-021).
//!
//! Every file and code is hostile input. [`parse`] checks format and version first,
//! refuses unknown fields and source kinds, validates the effect, and cleans and limits
//! the text fields. The `id` is the only input a file name is ever built from.

pub mod code;
pub mod store;
mod view;

pub use view::icon;

pub use store::Store;

use chroma_core::{EffectDef, Rgb, Scene};
use serde::{Deserialize, Serialize};

pub const FORMAT: &str = "openchroma.effect";
/// Highest file format version this build reads. Files are written with the lowest
/// version that holds them ([`EffectDef::format_version`], ADR-028), so effects without
/// gradient fills still open in 0.3.x.
pub const VERSION: u32 = 2;
pub const MAX_FILE_BYTES: usize = 64 * 1024;
pub const MAX_ID: usize = 48;
pub const MAX_NAME: usize = 48;
pub const MAX_DESCRIPTION: usize = 280;
pub const MAX_TAGS: usize = 8;
pub const MAX_TAG: usize = 24;
pub const MAX_LICENSE: usize = 48;
pub const DEFAULT_LICENSE: &str = "CC0-1.0";
pub const NEWER: &str = "This effect needs a newer OpenChroma";

/// Source kinds of formats 1 and 2. A new kind needs a new format version.
pub const KNOWN_KINDS: [&str; 12] = [
    "solid", "breath", "wave", "spectrum", "aurora", "screen", "gradient", "noise", "sparkle",
    "ripple", "reactive", "audio",
];

fn default_license() -> String {
    DEFAULT_LICENSE.into()
}

fn one() -> u32 {
    1
}

/// Suggested scene colours and speed for an effect.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Defaults {
    pub color: Rgb,
    pub accent: Rgb,
    pub speed: f32,
}

impl Default for Defaults {
    fn default() -> Self {
        let s = Scene::default();
        Self {
            color: s.color,
            accent: s.accent,
            speed: s.speed,
        }
    }
}

/// One shareable effect (`*.ocfx.json`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectFile {
    pub format: String,
    pub version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_license")]
    pub license: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default = "one")]
    pub revision: u32,
    #[serde(default)]
    pub defaults: Defaults,
    pub effect: EffectDef,
}

impl EffectFile {
    /// A new file around `def`, with an id derived from `name`.
    pub fn new(name: &str, def: EffectDef, defaults: Defaults) -> EffectFile {
        let name = clean_line(name);
        EffectFile {
            format: FORMAT.into(),
            version: def.format_version(),
            id: slug(&name),
            name,
            author: String::new(),
            description: String::new(),
            license: DEFAULT_LICENSE.into(),
            tags: Vec::new(),
            revision: 1,
            defaults,
            effect: def,
        }
    }
}

/// Removes control and invisible direction characters; line breaks and tabs become
/// spaces; runs of spaces collapse; the result is trimmed.
pub fn clean_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars() {
        let c = if c == '\n' || c == '\r' || c == '\t' {
            ' '
        } else {
            c
        };
        let invisible = matches!(
            c as u32,
            0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x2069 | 0xFEFF
        );
        if c.is_control() || invisible {
            continue;
        }
        if c == ' ' {
            if !space && !out.is_empty() {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out.truncate(out.trim_end().len());
    out
}

const RESERVED: [&str; 4] = ["con", "prn", "aux", "nul"];

/// Whether `id` is a valid file id: `[a-z0-9-]{1,48}` and not a Windows device name.
pub fn valid_id(id: &str) -> bool {
    let shape = (1..=MAX_ID).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let device = RESERVED.contains(&id)
        || ((id.starts_with("com") || id.starts_with("lpt"))
            && id.len() == 4
            && id.as_bytes()[3].is_ascii_digit());
    shape && !device
}

/// File id from a display name: lowercase ASCII letters and digits joined by dashes.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    let mut out = out.trim_end_matches('-').to_string();
    if out.is_empty() {
        out = "effect".into();
    }
    if !valid_id(&out) {
        out.push_str("-fx");
    }
    out
}

/// Parses an effect file from untrusted bytes. The file passes whole or is refused with
/// a reason a user can act on.
pub fn parse(bytes: &[u8]) -> Result<EffectFile, String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err("The effect is larger than 64 KiB, so it was refused".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "The effect is not UTF-8 text")?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("This is not a valid effect file ({e})"))?;
    let obj = value
        .as_object()
        .ok_or("This is not an OpenChroma effect")?;
    // Format and version first: a newer file must say so, not "unknown field".
    if obj.get("format").and_then(|v| v.as_str()) != Some(FORMAT) {
        return Err("This is not an OpenChroma effect".into());
    }
    match obj.get("version").and_then(|v| v.as_u64()) {
        Some(v) if v > u64::from(VERSION) => return Err(NEWER.into()),
        Some(v) if v >= 1 => {}
        _ => return Err("The effect file has no valid version".into()),
    }
    if let Some(layers) = obj
        .get("effect")
        .and_then(|e| e.get("layers"))
        .and_then(|l| l.as_array())
    {
        for layer in layers {
            if let Some(kind) = layer
                .get("source")
                .and_then(|s| s.get("kind"))
                .and_then(|k| k.as_str())
                && !KNOWN_KINDS.contains(&kind)
            {
                return Err(NEWER.into());
            }
        }
    }
    let mut file: EffectFile =
        serde_json::from_value(value).map_err(|e| format!("The effect file is not valid ({e})"))?;
    file.effect
        .validate()
        .map_err(|e| format!("The effect is not valid: {e}"))?;
    if !valid_id(&file.id) {
        return Err("The effect id must be 1 to 48 lowercase letters, digits or dashes".into());
    }
    file.name = clean_line(&file.name);
    file.author = clean_line(&file.author);
    file.description = clean_line(&file.description);
    file.license = clean_line(&file.license);
    if file.license.is_empty() {
        file.license = DEFAULT_LICENSE.into();
    }
    let tags: Vec<String> = file
        .tags
        .iter()
        .map(|t| clean_line(t))
        .filter(|t| !t.is_empty())
        .collect();
    file.tags = tags;
    let chars = |s: &str| s.chars().count();
    if file.name.is_empty() {
        return Err("The effect has no name".into());
    }
    if chars(&file.name) > MAX_NAME {
        return Err(format!("The name is longer than {MAX_NAME} characters"));
    }
    if chars(&file.author) > MAX_NAME {
        return Err(format!("The author is longer than {MAX_NAME} characters"));
    }
    if chars(&file.description) > MAX_DESCRIPTION {
        return Err(format!(
            "The description is longer than {MAX_DESCRIPTION} characters"
        ));
    }
    if chars(&file.license) > MAX_LICENSE {
        return Err("The licence name is too long".into());
    }
    if file.tags.len() > MAX_TAGS || file.tags.iter().any(|t| chars(t) > MAX_TAG) {
        return Err(format!(
            "An effect may have {MAX_TAGS} tags of at most {MAX_TAG} characters"
        ));
    }
    let d = file.defaults;
    if !d.speed.is_finite() || !(0.1..=4.0).contains(&d.speed) {
        return Err("The suggested speed must be between 0.1 and 4".into());
    }
    Ok(file)
}

/// Pretty JSON for files on disk.
pub fn to_json(file: &EffectFile) -> String {
    serde_json::to_string_pretty(file).unwrap_or_default()
}

/// The share code of a file.
pub fn share_code(file: &EffectFile) -> Result<String, String> {
    let json = serde_json::to_vec(file).map_err(|e| e.to_string())?;
    code::encode(&json)
}

/// Reads pasted text: an `OC1-` code or the JSON of an effect file.
pub fn from_text(text: &str) -> Result<EffectFile, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Paste a share code or the contents of an effect file first".into());
    }
    if code::looks_like_code(text) {
        parse(&code::decode(text)?)
    } else if text.starts_with('{') {
        parse(text.as_bytes())
    } else {
        Err("That isn't a share code (OC1-...) or an effect file".into())
    }
}

/// Copies a library effect into the scene. The scene's colours and speed change only
/// when the user asked for the effect's own.
pub fn apply(scene: &mut Scene, file: &EffectFile, use_colours: bool) {
    scene.effect = chroma_core::Effect::Custom;
    scene.custom = Some(file.effect.clone());
    scene.custom_name = file.name.clone();
    if use_colours {
        scene.color = file.defaults.color;
        scene.accent = file.defaults.accent;
        scene.speed = file.defaults.speed.clamp(0.1, 4.0);
    }
}

/// Saves `def` under `name` (an existing item with the same id is updated and its
/// revision bumped).
pub fn save(
    store: &Store,
    name: &str,
    author: &str,
    def: &EffectDef,
    defaults: Defaults,
) -> Result<EffectFile, String> {
    let mut file = EffectFile::new(name, def.clone(), defaults);
    file.author = clean_line(author).chars().take(MAX_NAME).collect();
    if file.name.is_empty() {
        return Err("Give the effect a name first".into());
    }
    file.name = file.name.chars().take(MAX_NAME).collect();
    store.save(file)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Mine,
    Community,
}

/// What the Library drawer keeps between frames.
pub struct LibraryState {
    pub store: Store,
    pub tab: Tab,
    pub items: Vec<EffectFile>,
    /// Files in the folder that could not be read.
    pub skipped: usize,
    pub loaded: bool,
    pub paste: String,
    pub paste_error: Option<String>,
    pub use_colours: bool,
    /// Item being renamed and the edit buffer.
    pub rename: Option<(String, String)>,
    pub confirm_delete: Option<String>,
    /// The Community tab (ADR-022).
    pub community: crate::community::Community,
}

impl LibraryState {
    /// The user's library under the state folder. Demo mode uses a separate folder
    /// with a few samples, so screenshots never touch real files.
    pub fn new(demo: bool) -> LibraryState {
        let store = if demo {
            let store = Store::new(std::env::temp_dir().join("openchroma-demo").join("library"));
            store::seed_demo(&store);
            store
        } else {
            Store::new(chroma_core::home().join("library"))
        };
        LibraryState {
            store,
            tab: Tab::Mine,
            items: Vec::new(),
            skipped: 0,
            loaded: false,
            paste: String::new(),
            paste_error: None,
            use_colours: false,
            rename: None,
            confirm_delete: None,
            community: Default::default(),
        }
    }

    pub fn reload(&mut self) {
        let (items, skipped) = self.store.list();
        self.items = items;
        self.skipped = skipped;
        self.loaded = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chroma_core::{Effect, effect::builtin};

    fn sample() -> EffectFile {
        let mut f = EffectFile::new(
            "Night sky",
            builtin(Effect::Starlight).unwrap(),
            Defaults::default(),
        );
        f.author = "Someone".into();
        f.tags = vec!["calm".into(), "stars".into()];
        f
    }

    #[test]
    fn code_round_trip() {
        for e in Effect::ALL {
            let mut f = sample();
            f.effect = builtin(e).unwrap();
            let code = share_code(&f).unwrap();
            assert!(code.starts_with("OC1-") && code.len() <= code::MAX_CODE_CHARS);
            assert_eq!(from_text(&code).unwrap(), f);
            // Line wrapping from a chat app does not matter.
            let wrapped: String = code
                .chars()
                .enumerate()
                .flat_map(|(i, c)| if i % 60 == 59 { vec![c, '\n'] } else { vec![c] })
                .collect();
            assert_eq!(from_text(&wrapped).unwrap(), f);
        }
        // Raw JSON pastes work too, and the pretty file form parses back.
        let f = sample();
        assert_eq!(from_text(&to_json(&f)).unwrap(), f);
    }

    #[test]
    fn damaged_code_is_refused_with_a_reason() {
        let code = share_code(&sample()).unwrap();
        // A changed character somewhere in the middle.
        let mid = code.len() / 2;
        let mut bytes = code.clone().into_bytes();
        bytes[mid] = if bytes[mid] == b'A' { b'B' } else { b'A' };
        let flipped = String::from_utf8(bytes).unwrap();
        let err = from_text(&flipped).unwrap_err();
        assert!(err.contains("damaged"), "{err}");
        // Cut short.
        let err = from_text(&code[..code.len() - 7]).unwrap_err();
        assert!(!err.is_empty());
        // Foreign characters.
        let err = from_text(&format!("{code}!")).unwrap_err();
        assert!(err.contains("belong"), "{err}");
        // Nothing after the prefix.
        assert!(from_text("OC1-").unwrap_err().contains("empty"));
        // Unknown flags mean a newer format.
        let mut raw = code::b64_decode(&code[4..]).unwrap();
        raw[0] = 7;
        let err = from_text(&format!("OC1-{}", code::b64_encode(&raw))).unwrap_err();
        assert_eq!(err, NEWER);
        // Too long to be a code at all.
        let long = format!("OC1-{}", "A".repeat(code::MAX_CODE_CHARS));
        assert!(from_text(&long).unwrap_err().contains("longer"));
        // A checksum over different JSON.
        let mut raw = code::b64_decode(&code[4..]).unwrap();
        let n = raw.len();
        raw[n - 1] ^= 0x55;
        let err = from_text(&format!("OC1-{}", code::b64_encode(&raw))).unwrap_err();
        assert!(err.contains("checksum"), "{err}");
        // Not a code, not JSON.
        assert!(from_text("hello").is_err());
    }

    #[test]
    fn inflation_is_capped() {
        // 1 MiB of spaces deflates to a few hundred bytes: a classic bomb.
        let bomb = vec![b' '; 1024 * 1024];
        let packed = miniz_oxide::deflate::compress_to_vec(&bomb, 9);
        let mut raw = vec![0u8];
        raw.extend_from_slice(&packed);
        raw.extend_from_slice(&code::fnv1a32(&bomb).to_le_bytes());
        let text = format!("OC1-{}", code::b64_encode(&raw));
        assert!(text.len() < code::MAX_CODE_CHARS);
        let err = code::decode(&text).unwrap_err();
        assert!(err.contains("64 KiB"), "{err}");
        // Just under the cap still unpacks (and is then judged as JSON).
        let fits = vec![b' '; MAX_FILE_BYTES];
        let packed = miniz_oxide::deflate::compress_to_vec(&fits, 9);
        let mut raw = vec![0u8];
        raw.extend_from_slice(&packed);
        raw.extend_from_slice(&code::fnv1a32(&fits).to_le_bytes());
        assert_eq!(
            code::decode(&format!("OC1-{}", code::b64_encode(&raw)))
                .unwrap()
                .len(),
            MAX_FILE_BYTES
        );
        // Files over 64 KiB are refused before parsing.
        let mut big = to_json(&sample()).into_bytes();
        big.resize(MAX_FILE_BYTES + 1, b' ');
        assert!(parse(&big).unwrap_err().contains("64 KiB"));
    }

    #[test]
    fn files_carry_the_lowest_format_that_holds_them() {
        use chroma_core::effect::{ColorBy, Fill, Paint, Source, Stop};
        let plain = sample();
        assert_eq!(plain.version, 1, "no gradient fill: still opens in 0.3.x");
        let mut def = builtin(Effect::Reactive).unwrap();
        if let Source::Reactive { gradient, .. } = &mut def.layers[1].source {
            *gradient = Some(Fill {
                stops: vec![
                    Stop {
                        at: 0.0,
                        color: Paint::Primary,
                    },
                    Stop {
                        at: 1.0,
                        color: Paint::Rgb([255, 0, 0]),
                    },
                ],
                by: ColorBy::Random,
            });
        }
        let file = EffectFile::new("Hot keys", def, Defaults::default());
        assert_eq!(file.version, 2);
        let back = parse(to_json(&file).as_bytes()).unwrap();
        assert_eq!(back, file);
        let back = from_text(&share_code(&file).unwrap()).unwrap();
        assert_eq!(back, file);
    }

    #[test]
    fn unknown_kind_says_newer_version() {
        let mut v: serde_json::Value = serde_json::from_str(&to_json(&sample())).unwrap();
        v["effect"]["layers"][1]["source"] = serde_json::json!({ "kind": "shader", "code": "x" });
        let err = parse(v.to_string().as_bytes()).unwrap_err();
        assert_eq!(err, NEWER);
        let mut v: serde_json::Value = serde_json::from_str(&to_json(&sample())).unwrap();
        v["version"] = (VERSION + 1).into();
        // Even with fields this version does not know.
        v["min_app"] = "0.4".into();
        assert_eq!(parse(v.to_string().as_bytes()).unwrap_err(), NEWER);
        // Through a share code as well.
        let code = code::encode(v.to_string().as_bytes()).unwrap();
        assert_eq!(from_text(&code).unwrap_err(), NEWER);
    }

    #[test]
    fn hostile_files_are_refused_or_cleaned() {
        let base = || -> serde_json::Value { serde_json::from_str(&to_json(&sample())).unwrap() };
        let refuse = |v: serde_json::Value| parse(v.to_string().as_bytes()).unwrap_err();
        let mut v = base();
        v["extra"] = 1.into();
        assert!(refuse(v).contains("not valid"));
        let mut v = base();
        v["format"] = "something.else".into();
        assert!(refuse(v).contains("not an OpenChroma effect"));
        let mut v = base();
        v["version"] = 0.into();
        assert!(refuse(v).contains("version"));
        for id in [
            "../evil",
            "UPPER",
            "",
            "a/b",
            "con",
            "com1",
            &"x".repeat(49),
        ] {
            let mut v = base();
            v["id"] = id.into();
            assert!(refuse(v).contains("id"), "{id}");
        }
        let mut v = base();
        v["name"] = "x".repeat(49).into();
        assert!(refuse(v).contains("name"));
        let mut v = base();
        v["description"] = "x".repeat(281).into();
        assert!(refuse(v).contains("description"));
        let mut v = base();
        v["tags"] = serde_json::json!(["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
        assert!(refuse(v).contains("tags"));
        let mut v = base();
        v["tags"] = serde_json::json!(["x".repeat(25)]);
        assert!(refuse(v).contains("tags"));
        let mut v = base();
        v["effect"]["layers"][0]["opacity"] = 3.into();
        assert!(refuse(v).contains("opacity"));
        let mut v = base();
        v["defaults"]["speed"] = 99.into();
        assert!(refuse(v).contains("speed"));
        // Control and direction characters are removed.
        let mut v = base();
        v["name"] = "Ni\u{202e}ght\u{0007}\nsky".into();
        v["license"] = "".into();
        let f = parse(v.to_string().as_bytes()).unwrap();
        assert_eq!(f.name, "Night sky");
        assert_eq!(f.license, DEFAULT_LICENSE);
        // License defaults when missing.
        let mut v = base();
        v.as_object_mut().unwrap().remove("license");
        assert_eq!(parse(v.to_string().as_bytes()).unwrap().license, "CC0-1.0");
        // Not UTF-8, not JSON, not an object.
        assert!(parse(&[0xff, 0xfe, 0x00]).is_err());
        assert!(parse(b"[1,2]").is_err());
        assert!(parse(b"{").is_err());
    }

    #[test]
    fn slugs_are_valid_ids() {
        assert_eq!(slug("Night sky"), "night-sky");
        assert_eq!(slug("  ../../Windows\\System32  "), "windows-system32");
        assert_eq!(slug("日本"), "effect");
        assert_eq!(slug("CON"), "con-fx");
        assert!(valid_id(&slug(&"Long name ".repeat(20))));
    }

    #[test]
    fn apply_copies_the_effect_and_colours_only_when_asked() {
        let mut f = sample();
        f.defaults = Defaults {
            color: [1, 2, 3],
            accent: [4, 5, 6],
            speed: 2.0,
        };
        let mut scene = Scene::default();
        apply(&mut scene, &f, false);
        assert_eq!(scene.effect, Effect::Custom);
        assert_eq!(scene.custom.as_ref(), Some(&f.effect));
        assert_eq!(scene.custom_name, "Night sky");
        assert_eq!(scene.color, Scene::default().color);
        apply(&mut scene, &f, true);
        assert_eq!(
            (scene.color, scene.accent, scene.speed),
            ([1, 2, 3], [4, 5, 6], 2.0)
        );
    }
}
