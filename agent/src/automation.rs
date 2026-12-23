//! Automatic, temporary lighting changes (ADR-016 item 3, ADR-025): lock, display off,
//! idle and per-app looks, resolved to one [`Override`]. Pure, so precedence is tested
//! without a session.

use chroma_core::{Config, IdleAction, Override};

/// What the session looks like right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    pub locked: bool,
    pub display_off: bool,
    pub idle_secs: u64,
    /// File name of the foreground program, lowercase. Compared in memory only.
    pub foreground: Option<String>,
}

/// Seconds of idleness that count: since the last input, or since a program last asked
/// Windows to keep the display on (a playing video, a game with a controller), whichever
/// is more recent. Windows' own display timer works the same way.
pub fn idle_secs(since_input: u64, since_display_held: Option<u64>) -> u64 {
    since_display_held.map_or(since_input, |held| since_input.min(held))
}

/// Brightness factor while idle with the Dim action.
pub const IDLE_DIM: f32 = 0.25;

/// The override for `state`. Precedence: off beats dim beats per-app look.
pub fn resolve(state: &State, cfg: &Config) -> Override {
    let app = &cfg.app;
    if app.automation_paused {
        return Override::default();
    }
    let idle = app.idle_minutes > 0 && state.idle_secs >= u64::from(app.idle_minutes) * 60;
    let off = if state.locked && app.off_on_lock {
        Some("PC locked")
    } else if state.display_off && app.off_on_display_off {
        Some("Display off")
    } else if idle && app.idle_action == IdleAction::Off {
        Some("Idle")
    } else {
        None
    };
    if let Some(reason) = off {
        return Override {
            reason: reason.into(),
            enabled: Some(false),
            ..Default::default()
        };
    }
    let mut out = Override::default();
    if let Some(profile) = state
        .foreground
        .as_deref()
        .and_then(|exe| rule_for(cfg, exe))
        && profile != cfg.active_profile
        && let Some(scene) = cfg.profiles.get(profile)
    {
        out.reason = format!("App rule: {profile}");
        out.look = Some(scene.clone());
    }
    if idle && app.idle_action == IdleAction::Dim {
        out.reason = if out.reason.is_empty() {
            "Idle".into()
        } else {
            format!("{}, idle", out.reason)
        };
        out.dim = Some(IDLE_DIM);
    }
    out
}

/// The profile of the first rule matching `exe` (file name, any case, any path).
pub fn rule_for<'a>(cfg: &'a Config, exe: &str) -> Option<&'a str> {
    let exe = file_name(exe);
    cfg.app
        .rules
        .iter()
        .find(|r| !r.exe.trim().is_empty() && file_name(r.exe.trim()).eq_ignore_ascii_case(exe))
        .map(|r| r.profile.as_str())
}

/// The last path component (rules may have been typed with a folder).
pub fn file_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chroma_core::{AppRule, Effect, Scene};

    fn cfg() -> Config {
        let mut cfg = Config::default();
        cfg.profiles.insert("Default".into(), Scene::default());
        cfg.profiles.insert(
            "Game".into(),
            Scene {
                effect: Effect::Spectrum,
                ..Scene::default()
            },
        );
        cfg.active_profile = "Default".into();
        cfg.app.rules.push(AppRule {
            exe: r"C:\Games\Game.EXE".into(),
            profile: "Game".into(),
        });
        cfg
    }

    #[test]
    fn precedence_off_beats_dim_beats_app_look() {
        let mut cfg = cfg();
        cfg.app.off_on_lock = true;
        cfg.app.idle_minutes = 1;
        cfg.app.idle_action = IdleAction::Dim;
        let mut state = State {
            foreground: Some("game.exe".into()),
            ..State::default()
        };
        let o = resolve(&state, &cfg);
        assert_eq!(o.look.unwrap().effect, Effect::Spectrum);
        assert!(o.dim.is_none() && o.enabled.is_none());

        state.idle_secs = 60;
        let o = resolve(&state, &cfg);
        assert!(
            o.look.is_some() && o.dim == Some(IDLE_DIM),
            "dim stacks on the look"
        );

        state.locked = true;
        let o = resolve(&state, &cfg);
        assert_eq!(o.enabled, Some(false));
        assert!(o.look.is_none() && o.dim.is_none(), "off wins alone");
        assert_eq!(o.reason, "PC locked");

        cfg.app.automation_paused = true;
        assert!(!resolve(&state, &cfg).is_active());
    }

    #[test]
    fn rule_matching_ignores_case_and_folders() {
        let cfg = cfg();
        assert_eq!(rule_for(&cfg, "GAME.exe"), Some("Game"));
        assert_eq!(rule_for(&cfg, r"D:\other\game.exe"), Some("Game"));
        assert_eq!(rule_for(&cfg, "game2.exe"), None);
        // The rule's own profile already active: nothing to override.
        let mut active = cfg.clone();
        active.active_profile = "Game".into();
        let state = State {
            foreground: Some("game.exe".into()),
            ..State::default()
        };
        assert!(!resolve(&state, &active).is_active());
    }

    #[test]
    fn a_playing_video_is_not_idle() {
        assert_eq!(idle_secs(900, None), 900);
        assert_eq!(idle_secs(900, Some(0)), 0, "playing");
        assert_eq!(idle_secs(900, Some(40)), 40, "ended 40 s ago");
        assert_eq!(idle_secs(5, Some(40)), 5, "input since then");
    }

    #[test]
    fn idle_timing_and_display_defaults() {
        let mut cfg = cfg();
        let mut state = State {
            idle_secs: 10_000,
            ..State::default()
        };
        assert!(!resolve(&state, &cfg).is_active(), "idle never by default");
        cfg.app.idle_minutes = 5;
        state.idle_secs = 299;
        assert!(!resolve(&state, &cfg).is_active());
        state.idle_secs = 300;
        assert_eq!(resolve(&state, &cfg).enabled, Some(false));
        let display = State {
            display_off: true,
            ..State::default()
        };
        assert_eq!(
            resolve(&display, &cfg).reason,
            "Display off",
            "on by default"
        );
        let locked = State {
            locked: true,
            ..State::default()
        };
        assert!(
            !resolve(&locked, &cfg).is_active(),
            "lock is off by default"
        );
    }
}
