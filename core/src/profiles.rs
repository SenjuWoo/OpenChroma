//! Named scene profiles. `Config.scene` is always the live scene; `active_profile` names
//! the profile it belongs to. The desk layout (placements and strip lengths) and the
//! hardware corrections (fan chains, colour order, balance, power limit) describe
//! physical hardware, so every profile holds the same ones (ADR-030).

use crate::{Config, DeviceSettings, Scene};
use std::collections::BTreeMap;

pub const DEFAULT_NAME: &str = "Default";
pub const MAX_NAME: usize = 32;

/// Makes sure there is at least one profile and that the active one exists, and gathers
/// hardware corrections that 0.5 and older stored in a single profile.
pub fn ensure(cfg: &mut Config) {
    if cfg.profiles.is_empty() {
        cfg.profiles
            .insert(DEFAULT_NAME.to_string(), cfg.scene.clone());
        cfg.active_profile = DEFAULT_NAME.to_string();
    }
    // First, while every profile still has its own: storing the live scene replaces them.
    adopt_corrections(cfg);
    if !cfg.profiles.contains_key(&cfg.active_profile) {
        cfg.active_profile = cfg.profiles.keys().next().cloned().unwrap_or_default();
        sync_active(cfg);
    }
}

/// Stores the live scene into the active profile and its hardware corrections into
/// every other one.
pub fn sync_active(cfg: &mut Config) {
    let Config {
        scene,
        profiles,
        active_profile,
        ..
    } = cfg;
    for (name, slot) in profiles {
        if name == active_profile {
            if slot != scene {
                *slot = scene.clone();
            }
        } else {
            carry_corrections(scene, slot);
        }
    }
}

fn carry_layout(from: &Scene, to: &mut Scene) {
    to.placements = from.placements.clone();
    for (key, d) in &mut to.devices {
        if !from.devices.contains_key(key) {
            d.strip_lengths.clear();
        }
    }
    for (key, settings) in &from.devices {
        to.devices.entry(key.clone()).or_default().strip_lengths = settings.strip_lengths.clone();
    }
    carry_corrections(from, to);
}

const NEUTRAL: [f32; 3] = [1.0; 3];

/// Whether the device has any setting that describes its hardware rather than a look.
fn corrected(d: &DeviceSettings) -> bool {
    !d.components.is_empty()
        || !d.color_order.is_empty()
        || !d.part_balance.is_empty()
        || !d.power_limit.is_empty()
        || d.balance != NEUTRAL
}

/// Makes `to` use exactly the corrections of `from`. A device `from` does not list has
/// none: the studio drops the entry of a device that is back to its defaults.
fn carry_corrections(from: &Scene, to: &mut Scene) {
    let none = DeviceSettings::default();
    let dropped: Vec<String> = to
        .devices
        .iter()
        .filter(|(key, d)| corrected(d) && !from.devices.contains_key(*key))
        .map(|(key, _)| key.clone())
        .collect();
    for (key, source) in from
        .devices
        .iter()
        .chain(dropped.iter().map(|key| (key, &none)))
    {
        let same = match to.devices.get(key) {
            None => !corrected(source),
            Some(d) => {
                d.components == source.components
                    && d.color_order == source.color_order
                    && d.part_balance == source.part_balance
                    && d.power_limit == source.power_limit
                    && d.balance == source.balance
            }
        };
        if same {
            continue;
        }
        let d = to.devices.entry(key.clone()).or_default();
        d.components = source.components.clone();
        d.color_order = source.color_order.clone();
        d.part_balance = source.part_balance.clone();
        d.power_limit = source.power_limit.clone();
        d.balance = source.balance;
    }
}

/// Fills corrections the live scene lacks from the other profiles. Since 0.6 every save
/// writes the same corrections to all profiles, so this only finds something in an older
/// file, where a power limit set in one profile was missing in the next.
fn adopt_corrections(cfg: &mut Config) {
    fn fill<V: Clone>(to: &mut BTreeMap<String, V>, from: &BTreeMap<String, V>) {
        for (part, value) in from {
            to.entry(part.clone()).or_insert_with(|| value.clone());
        }
    }
    for (name, scene) in &cfg.profiles {
        if *name == cfg.active_profile {
            continue;
        }
        for (key, source) in scene.devices.iter().filter(|(_, d)| corrected(d)) {
            let d = cfg.scene.devices.entry(key.clone()).or_default();
            fill(&mut d.components, &source.components);
            fill(&mut d.color_order, &source.color_order);
            fill(&mut d.part_balance, &source.part_balance);
            fill(&mut d.power_limit, &source.power_limit);
            if d.balance == NEUTRAL {
                d.balance = source.balance;
            }
        }
    }
    sync_active(cfg);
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
    fn hardware_corrections_are_shared_and_looks_are_not() {
        let mut cfg = Config::default();
        ensure(&mut cfg);
        let board = cfg.scene.devices.entry("board".into()).or_default();
        board.power_limit.insert("argb3".into(), 0.21);
        board.part_balance.insert("argb3".into(), [0.85, 0.7, 1.0]);
        board
            .color_order
            .insert("argb3".into(), crate::ColorOrder::Grb);
        board.balance = [0.7, 0.65, 1.0];
        board.brightness = 0.4;
        board.color_override = Some([1, 2, 3]);
        let second = create(&mut cfg);
        let board = &cfg.scene.devices["board"];
        assert_eq!(board.power_limit["argb3"], 0.21, "a new profile is limited");
        assert_eq!(board.part_balance["argb3"], [0.85, 0.7, 1.0]);
        assert_eq!(board.color_order["argb3"], crate::ColorOrder::Grb);
        assert_eq!(board.balance, [0.7, 0.65, 1.0]);
        assert_eq!(board.brightness, 1.0, "looks stay with their profile");
        assert_eq!(board.color_override, None);

        // Removing a correction removes it everywhere, also after a restart.
        let board = cfg.scene.devices.get_mut("board").unwrap();
        board.power_limit.clear();
        sync_active(&mut cfg);
        ensure(&mut cfg);
        assert!(cfg.scene.devices["board"].power_limit.is_empty());
        assert!(switch(&mut cfg, DEFAULT_NAME));
        let board = &cfg.scene.devices["board"];
        assert!(board.power_limit.is_empty());
        assert_eq!(board.color_override, Some([1, 2, 3]));
        assert!(switch(&mut cfg, &second));

        // A device back to all defaults loses its whole entry in the studio.
        for reset in 0..2 {
            let board = cfg.scene.devices.entry("board".into()).or_default();
            board.balance = [0.7, 0.65, 1.0];
            board.strip_lengths.insert("argb3".into(), 30);
            sync_active(&mut cfg);
            cfg.scene.devices.remove("board");
            sync_active(&mut cfg);
            if reset == 1 {
                ensure(&mut cfg);
            }
            for name in [DEFAULT_NAME, second.as_str()] {
                assert!(switch(&mut cfg, name));
                let board = cfg.scene.devices.get("board");
                assert!(board.is_none_or(|d| !corrected(d) && d.strip_lengths.is_empty()));
            }
        }
    }

    #[test]
    fn corrections_survive_a_missing_active_profile() {
        let mut cfg = Config::default();
        let mut limited = Scene::default();
        let d = limited.devices.entry("board".into()).or_default();
        d.power_limit.insert("argb3".into(), 0.21);
        cfg.profiles.insert("Aurora".into(), limited);
        cfg.active_profile = "Gone".into();
        ensure(&mut cfg);
        assert_eq!(cfg.active_profile, "Aurora");
        for scene in [&cfg.scene, &cfg.profiles["Aurora"]] {
            assert_eq!(scene.devices["board"].power_limit["argb3"], 0.21);
        }
    }

    #[test]
    fn corrections_from_one_profile_of_an_older_file_reach_all() {
        // As 0.5 saved it: the limit only in the profile where it was set.
        let mut cfg = Config::default();
        let mut limited = Scene::default();
        let d = limited.devices.entry("board".into()).or_default();
        d.power_limit.insert("argb3".into(), 0.21);
        d.power_limit.insert("argb2".into(), 0.9);
        let mut live = Scene::default();
        let d = live.devices.entry("board".into()).or_default();
        d.power_limit.insert("argb2".into(), 0.5);
        cfg.profiles.insert("Aurora".into(), limited);
        cfg.profiles.insert("Default".into(), live.clone());
        cfg.active_profile = "Default".into();
        cfg.scene = live;
        ensure(&mut cfg);
        for scene in [
            &cfg.scene,
            &cfg.profiles["Aurora"],
            &cfg.profiles["Default"],
        ] {
            let limit = &scene.devices["board"].power_limit;
            assert_eq!(limit["argb3"], 0.21, "gap filled");
            assert_eq!(limit["argb2"], 0.5, "the live value wins");
        }
        let before = cfg.clone();
        ensure(&mut cfg);
        assert_eq!(cfg, before, "settles after one pass");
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
