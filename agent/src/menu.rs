//! The tray menu as data (ADR-015 item 3), built fresh each time it opens.

use chroma_core::Config;

pub const OPEN: u32 = 1;
pub const LIGHTING: u32 = 2;
pub const PAUSE: u32 = 3;
pub const START_ENGINE: u32 = 4;
pub const QUIT: u32 = 5;
/// Profile items are `PROFILE_BASE + index` in sorted profile order.
pub const PROFILE_BASE: u32 = 100;
pub const MAX_PROFILES: usize = 200;

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Action {
        id: u32,
        label: String,
        checked: bool,
        default: bool,
    },
    Submenu {
        label: String,
        items: Vec<Item>,
    },
    Separator,
}

fn action(id: u32, label: &str) -> Item {
    Item::Action {
        id,
        label: label.into(),
        checked: false,
        default: false,
    }
}

/// The menu for the current settings and engine state.
pub fn build(cfg: &Config, engine_alive: bool) -> Vec<Item> {
    let mut items = vec![
        Item::Action {
            id: OPEN,
            label: "Open OpenChroma".into(),
            checked: false,
            default: true,
        },
        Item::Separator,
        Item::Action {
            id: LIGHTING,
            label: "Lighting".into(),
            checked: cfg.enabled,
            default: false,
        },
    ];
    if cfg.profiles.len() > 1 {
        let profiles = cfg
            .profiles
            .keys()
            .take(MAX_PROFILES)
            .enumerate()
            .map(|(i, name)| Item::Action {
                id: PROFILE_BASE + i as u32,
                label: menu_text(name),
                checked: *name == cfg.active_profile,
                default: false,
            })
            .collect();
        items.push(Item::Submenu {
            label: "Profiles".into(),
            items: profiles,
        });
    }
    if !cfg.app.rules.is_empty() {
        items.push(Item::Action {
            id: PAUSE,
            label: "Pause automation".into(),
            checked: cfg.app.automation_paused,
            default: false,
        });
    }
    if !engine_alive {
        items.push(action(START_ENGINE, "Start lighting engine"));
    }
    items.push(Item::Separator);
    items.push(action(QUIT, "Quit OpenChroma"));
    items
}

/// The profile a menu id selects.
pub fn profile_for(cfg: &Config, id: u32) -> Option<String> {
    let index = id.checked_sub(PROFILE_BASE)? as usize;
    cfg.profiles.keys().nth(index).cloned()
}

/// Profile names are user text: `&` would become an accelerator underline.
fn menu_text(name: &str) -> String {
    name.replace('&', "&&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chroma_core::{AppRule, Scene};

    fn ids(items: &[Item]) -> Vec<u32> {
        items
            .iter()
            .flat_map(|i| match i {
                Item::Action { id, .. } => vec![*id],
                Item::Submenu { items, .. } => ids(items),
                Item::Separator => vec![],
            })
            .collect()
    }

    #[test]
    fn menu_follows_settings_and_engine_state() {
        let mut cfg = Config::default();
        let items = build(&cfg, true);
        assert_eq!(ids(&items), vec![OPEN, LIGHTING, QUIT]);
        assert!(matches!(&items[0], Item::Action { default: true, .. }));
        assert!(matches!(&items[2], Item::Action { checked: true, .. }));

        cfg.enabled = false;
        cfg.profiles.insert("A & B".into(), Scene::default());
        cfg.profiles.insert("Night".into(), Scene::default());
        cfg.active_profile = "Night".into();
        cfg.app.rules.push(AppRule {
            exe: "game.exe".into(),
            profile: "Night".into(),
        });
        let items = build(&cfg, false);
        assert_eq!(
            ids(&items),
            vec![
                OPEN,
                LIGHTING,
                PROFILE_BASE,
                PROFILE_BASE + 1,
                PAUSE,
                START_ENGINE,
                QUIT
            ]
        );
        let Item::Submenu { items: sub, .. } = &items[3] else {
            panic!("profiles submenu")
        };
        assert!(matches!(&sub[0], Item::Action { label, checked: false, .. } if label == "A && B"));
        assert!(matches!(&sub[1], Item::Action { checked: true, .. }));
        assert_eq!(
            profile_for(&cfg, PROFILE_BASE + 1).as_deref(),
            Some("Night")
        );
        assert_eq!(profile_for(&cfg, PROFILE_BASE + 9), None);
        assert_eq!(profile_for(&cfg, OPEN), None);
    }
}
