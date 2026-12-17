//! Persistent user choices from the tray and hotkeys (ADR-016 item 1). With a studio
//! open they are forwarded to it (it owns the live scene and saves); otherwise the
//! agent applies them to `settings.json` under the settings lock and tells the engine.

use chroma_core::{
    Command, CommandMsg, Config,
    bus::{Channel, Event},
    ipc,
};
use std::path::Path;

pub struct Sender {
    command: Channel,
    command_event: Event,
    control: Channel,
    wake: Event,
    seq: u64,
    scratch: Vec<u8>,
}

impl Sender {
    pub fn open() -> std::io::Result<Self> {
        Ok(Self {
            command: ipc::channel(ipc::COMMAND)?,
            command_event: Event::open(ipc::EVENT_COMMAND)?,
            control: ipc::channel(ipc::CONTROL)?,
            wake: Event::open(ipc::EVENT_WAKE)?,
            seq: chroma_core::now_ms(),
            scratch: Vec::with_capacity(4096),
        })
    }

    /// Runs `command`. Returns the settings after it when the agent applied it itself.
    pub fn run(&mut self, home: &Path, command: Command) -> Result<Option<Config>, String> {
        if ipc::studio_open() {
            self.seq += 1;
            let msg = CommandMsg {
                seq: self.seq,
                command,
            };
            ipc::send_json(&mut self.command, &msg, &mut self.scratch)
                .map_err(|e| e.to_string())?;
            self.command_event.set();
            return Ok(None);
        }
        let mut changed = false;
        let cfg = chroma_core::with_settings_lock(home, |cfg| {
            changed = command.apply(cfg);
            changed
        })?;
        if changed {
            self.send_control(&cfg);
        }
        Ok(Some(cfg))
    }

    /// Sends the saved scene to a running engine.
    pub fn send_control(&mut self, cfg: &Config) {
        if ipc::send_json(&mut self.control, &cfg.control(), &mut self.scratch).is_ok() {
            self.wake.set();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chroma_core::Scene;

    #[test]
    fn commands_change_saved_settings_without_a_studio() {
        let dir = std::env::temp_dir().join(format!("oc-agent-cmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut cfg = Config::default();
        cfg.profiles.insert("A".into(), Scene::default());
        cfg.profiles.insert("B".into(), Scene::default());
        cfg.active_profile = "A".into();
        chroma_core::storage::save_to(&dir, &mut cfg).unwrap();

        let mut changed = false;
        let after = chroma_core::with_settings_lock(&dir, |c| {
            changed = Command::NextProfile.apply(c);
            changed
        })
        .unwrap();
        assert!(changed);
        assert_eq!(after.active_profile, "B");
        let after =
            chroma_core::with_settings_lock(&dir, |c| Command::ToggleLighting.apply(c)).unwrap();
        assert!(!after.enabled);
        let on_disk = chroma_core::storage::load_from(&dir).unwrap();
        assert_eq!(
            (on_disk.active_profile.as_str(), on_disk.enabled),
            ("B", false)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn each_command_applies() {
        let mut cfg = Config::default();
        assert!(Command::SetLighting(false).apply(&mut cfg));
        assert!(!Command::SetLighting(false).apply(&mut cfg), "no change");
        assert!(Command::ToggleLighting.apply(&mut cfg) && cfg.enabled);
        cfg.scene.brightness = 0.5;
        assert!(Command::Brightness(0.1).apply(&mut cfg));
        assert!((cfg.scene.brightness - 0.6).abs() < 1e-6);
        assert!(Command::Brightness(-5.0).apply(&mut cfg));
        assert!(
            (cfg.scene.brightness - 0.05).abs() < 1e-6,
            "never fully dark"
        );
        assert!(!Command::Brightness(f32::NAN).apply(&mut cfg));
        assert!(
            !Command::NextProfile.apply(&mut cfg),
            "one profile: nothing to do"
        );
        cfg.profiles.insert("Z".into(), Scene::default());
        assert!(Command::PreviousProfile.apply(&mut cfg));
        assert!(Command::Profile("Default".into()).apply(&mut cfg));
        assert!(!Command::Profile("missing".into()).apply(&mut cfg));
    }
}
