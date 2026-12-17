//! Named scene profiles. `Config.scene` is always the live scene; `active_profile` names
//! the profile it belongs to. The desk layout (placements and strip lengths) describes
//! physical hardware, so it follows the user across profiles.

use crate::{Config, Scene};

pub const DEFAULT_NAME: &str = "Default";
pub const MAX_NAME: usize = 32;

/// Makes sure there is at least one profile and that the active one exists.
pub fn ensure(cfg: &mut Config) {
    if cfg.profiles.is_empty() {
        cfg.profiles
            .insert(DEFAULT_NAME.to_string(), cfg.scene.clone());
        cfg.active_profile = DEFAULT_NAME.to_string();
    } else if !cfg.profiles.contains_key(&cfg.active_profile) {
        cfg.active_profile = cfg.profiles.keys().next().cloned().unwrap_or_default();
        sync_active(cfg);
    }
}

/// Stores the live scene into the active profile.
pub fn sync_active(cfg: &mut Config) {
    if let Some(slot) = cfg.profiles.get_mut(&cfg.active_profile)
        && *slot != cfg.scene
    {
        *slot = cfg.scene.clone();
    }
}

fn carry_layout(from: &Scene, to: &mut Scene) {
    to.placements = from.placements.clone();
    for (key, settings) in &from.devices {
        to.devices.entry(key.clone()).or_default().strip_lengths = settings.strip_lengths.clone();
    }
}

/// Switches to `name`, keeping the current desk layout. Returns false if it is unknown.
pub fn switch(cfg: &mut Config, name: &str) -> bool {
    if !cfg.profiles.contains_key(name) {
        return false;
    }
    sync_active(cfg);
    let mut next = cfg.profiles[name].clone();
    carry_layout(&cfg.scene, &mut next);
    cfg.scene = next;
    cfg.active_profile = name.to_string();
    sync_active(cfg);
    true
}

fn unique(cfg: &Config, base: &str) -> String {
    let base: String = base.trim().chars().take(MAX_NAME - 3).collect();
    if !cfg.profiles.contains_key(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(|name| !cfg.profiles.contains_key(name))
        .unwrap_or_default()
}

/// Creates a fresh profile (default effect, current layout) and switches to it.
pub fn create(cfg: &mut Config) -> String {
    let name = unique(cfg, "Profile");
    let mut scene = Scene::default();
    carry_layout(&cfg.scene, &mut scene);
    cfg.profiles.insert(name.clone(), scene);
    switch(cfg, &name);
    name
}

/// Copies `name` (including its effect) under a new name and switches to the copy.
pub fn duplicate(cfg: &mut Config, name: &str) -> Option<String> {
    sync_active(cfg);
    let scene = cfg.profiles.get(name)?.clone();
    let copy = unique(cfg, &format!("{name} copy"));
    cfg.profiles.insert(copy.clone(), scene);
    switch(cfg, &copy);
    Some(copy)
}

pub fn rename(cfg: &mut Config, old: &str, new: &str) -> Result<(), String> {
    let new = new.trim();
    if new.is_empty() {
        return Err("A profile needs a name".into());
    }
    if new.chars().count() > MAX_NAME {
        return Err(format!("Keep names under {MAX_NAME} characters"));
    }
    if new == old {
        return Ok(());
    }
    if cfg.profiles.contains_key(new) {
        return Err(format!("\"{new}\" already exists"));
    }
    let scene = cfg
        .profiles
        .remove(old)
        .ok_or_else(|| "That profile no longer exists".to_string())?;
    cfg.profiles.insert(new.to_string(), scene);
    if cfg.active_profile == old {
        cfg.active_profile = new.to_string();
    }
    Ok(())
}

/// Deletes a profile. The last profile cannot be deleted; deleting the active one
/// switches to the first remaining profile.
pub fn delete(cfg: &mut Config, name: &str) -> bool {
    if cfg.profiles.len() <= 1 || !cfg.profiles.contains_key(name) {
        return false;
    }
    let was_active = cfg.active_profile == name;
    if was_active {
        let layout = cfg.scene.clone();
        cfg.profiles.remove(name);
        let next = cfg.profiles.keys().next().cloned().unwrap_or_default();
        let mut scene = cfg.profiles[&next].clone();
        carry_layout(&layout, &mut scene);
        cfg.scene = scene;
        cfg.active_profile = next;
        sync_active(cfg);
    } else {
        cfg.profiles.remove(name);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Effect, Placement};

    fn moved(cfg: &mut Config, x: f32) {
        cfg.scene.placements.insert(
            "kb/keys".into(),
            Placement {
                x,
                ..Placement::default()
            },
        );
    }

    #[test]
    fn ensure_creates_default_from_live_scene() {
        let mut cfg = Config::default();
        cfg.scene.effect = Effect::Aurora;
        ensure(&mut cfg);
        assert_eq!(cfg.active_profile, DEFAULT_NAME);
        assert_eq!(cfg.profiles[DEFAULT_NAME].effect, Effect::Aurora);
        cfg.active_profile = "gone".into();
        ensure(&mut cfg);
        assert_eq!(cfg.active_profile, DEFAULT_NAME);
    }

    #[test]
    fn switching_keeps_effects_apart_and_layout_shared() {
        let mut cfg = Config::default();
        ensure(&mut cfg);
        cfg.scene.effect = Effect::Solid;
        let second = create(&mut cfg);
        assert_eq!(second, "Profile");
        assert_eq!(cfg.active_profile, "Profile");
        assert_eq!(cfg.scene.effect, Scene::default().effect);
        cfg.scene.effect = Effect::Spectrum;
        moved(&mut cfg, 0.3);
        assert!(switch(&mut cfg, DEFAULT_NAME));
        assert_eq!(cfg.scene.effect, Effect::Solid, "effect restored");
        assert_eq!(cfg.scene.placements["kb/keys"].x, 0.3, "layout carried");
        assert!(switch(&mut cfg, "Profile"));
        assert_eq!(cfg.scene.effect, Effect::Spectrum, "edits were kept");
        assert!(!switch(&mut cfg, "missing"));
    }

    #[test]
    fn device_names_are_global_across_profiles() {
        let mut cfg = Config::default();
        ensure(&mut cfg);
        assert!(cfg.set_device_name("kb", "  Desk keyboard ").unwrap());
        let second = create(&mut cfg);
        assert_eq!(
            cfg.device_names["kb"], "Desk keyboard",
            "trimmed, kept on create"
        );
        assert!(cfg.set_device_name("mouse", "Left hand").unwrap());
        assert!(switch(&mut cfg, DEFAULT_NAME));
        assert_eq!(cfg.device_names["kb"], "Desk keyboard");
        assert_eq!(
            cfg.device_names["mouse"], "Left hand",
            "named in another profile"
        );
        assert!(switch(&mut cfg, &second));
        assert!(delete(&mut cfg, &second));
        assert_eq!(cfg.device_names.len(), 2, "deleting a profile keeps names");
        assert!(cfg.set_device_name("kb", "").unwrap(), "empty clears");
        assert!(!cfg.device_names.contains_key("kb"));
        assert!(!cfg.set_device_name("kb", " ").unwrap(), "nothing to clear");
    }

    #[test]
    fn painted_leds_belong_to_each_profile() {
        let mut cfg = Config::default();
        ensure(&mut cfg);
        let paint = |cfg: &mut Config, led: u32, color: crate::Rgb| {
            let dev = cfg.scene.devices.entry("board".into()).or_default();
            dev.led_colors.insert(led, color);
            dev.strip_lengths.insert("argb1".into(), 12);
        };
        paint(&mut cfg, 3, [255, 0, 0]);
        let second = create(&mut cfg);
        let board = &cfg.scene.devices["board"];
        assert!(
            board.led_colors.is_empty(),
            "a new profile starts unpainted"
        );
        assert_eq!(board.strip_lengths["argb1"], 12, "layout still carried");
        paint(&mut cfg, 7, [0, 0, 255]);
        assert!(switch(&mut cfg, DEFAULT_NAME));
        let leds = &cfg.scene.devices["board"].led_colors;
        assert_eq!(leds.len(), 1);
        assert_eq!(leds[&3], [255, 0, 0]);
        assert!(switch(&mut cfg, &second));
        let leds = &cfg.scene.devices["board"].led_colors;
        assert_eq!(leds.len(), 1);
        assert_eq!(leds[&7], [0, 0, 255]);
    }

    #[test]
    fn duplicate_rename_delete() {
        let mut cfg = Config::default();
        ensure(&mut cfg);
        cfg.scene.effect = Effect::Breath;
        let copy = duplicate(&mut cfg, DEFAULT_NAME).unwrap();
        assert_eq!(copy, "Default copy");
        assert_eq!(cfg.scene.effect, Effect::Breath);
        assert_eq!(duplicate(&mut cfg, DEFAULT_NAME).unwrap(), "Default copy 2");

        assert!(rename(&mut cfg, &copy, "  ").is_err());
        assert!(rename(&mut cfg, &copy, DEFAULT_NAME).is_err());
        assert!(rename(&mut cfg, &copy, &"x".repeat(40)).is_err());
        rename(&mut cfg, "Default copy 2", "Night").unwrap();
        assert_eq!(cfg.active_profile, "Night");
        assert!(cfg.profiles.contains_key("Night"));

        moved(&mut cfg, 0.7);
        assert!(delete(&mut cfg, "Night"));
        assert_eq!(cfg.active_profile, DEFAULT_NAME);
        assert_eq!(cfg.scene.placements["kb/keys"].x, 0.7);
        assert!(delete(&mut cfg, &copy));
        assert!(!delete(&mut cfg, DEFAULT_NAME), "last profile stays");
        assert_eq!(cfg.profiles.len(), 1);
    }
}
