//! App settings (ADR-025): tray and close behaviour, automation, hotkeys, experimental
//! devices, the community opt-in, diagnostics and restore defaults; plus the first-run
//! card.

use crate::{
    app::{Drawer, Studio, Tone},
    desk::{self, AMBER, CORAL, FAINT, MINT, MUTED, RAISED, TEXT, alpha},
    widgets,
};
use chroma_core::{AppRule, Config, IdleAction, keys, profiles};
use eframe::egui::{self, Frame, Id, Margin, RichText, Ui, vec2};

/// The community index the app offers when the user opts in (ADR-022).
pub const DEFAULT_COMMUNITY_INDEX: &str =
    "https://raw.githubusercontent.com/SenjuWoo/openchroma-library/main/index.json";
const MAX_RULES: usize = 64;

fn card(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(RAISED)
        .corner_radius(14)
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            add(ui);
        });
}

fn switch(ui: &mut Ui, label: &str, on: &mut bool) -> bool {
    widgets::row(ui, label, |ui| widgets::toggle(ui, on).changed())
}

/// egui key to the hotkey text the agent parses.
fn key_text(key: egui::Key) -> Option<String> {
    use egui::Key;
    Some(match key {
        Key::ArrowUp => "Up".into(),
        Key::ArrowDown => "Down".into(),
        Key::ArrowLeft => "Left".into(),
        Key::ArrowRight => "Right".into(),
        Key::PageUp => "PageUp".into(),
        Key::PageDown => "PageDown".into(),
        Key::Home => "Home".into(),
        Key::End => "End".into(),
        Key::Insert => "Insert".into(),
        Key::Delete => "Delete".into(),
        Key::Space => "Space".into(),
        Key::Plus | Key::Equals => "Plus".into(),
        Key::Minus => "Minus".into(),
        k => {
            let name = k.name();
            let single = name.len() == 1 && name.as_bytes()[0].is_ascii_alphanumeric();
            let function = name.starts_with('F') && name[1..].parse::<u8>().is_ok();
            if single || function {
                name.to_string()
            } else {
                return None;
            }
        }
    })
}

/// A recorded binding: needs Ctrl or Alt, so plain typing never triggers it.
fn binding(key: egui::Key, mods: egui::Modifiers) -> Option<String> {
    if !(mods.ctrl || mods.alt) {
        return None;
    }
    let mut text = String::new();
    for (on, name) in [
        (mods.ctrl, "Ctrl"),
        (mods.alt, "Alt"),
        (mods.shift, "Shift"),
    ] {
        if on {
            text.push_str(name);
            text.push('+');
        }
    }
    text.push_str(&key_text(key)?);
    keys::hotkey(&text).map(|_| text)
}

/// Text for the clipboard: versions, devices and engine health. No paths, serials or
/// user names.
pub fn diagnostics(studio: &Studio) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let _ = writeln!(out, "OpenChroma studio {}", env!("CARGO_PKG_VERSION"));
    match &studio.status {
        Some(s) => {
            let _ = writeln!(
                out,
                "Engine {}: cpu {:.1}%, memory {:.1} MB, up {} s, lighting {}",
                s.version,
                s.cpu,
                s.ram_mb,
                s.uptime_secs,
                if s.enabled { "on" } else { "off" }
            );
            let _ = writeln!(
                out,
                "Screen capture: {} ({:.0} fps, {} recoveries)",
                if s.capture.state.is_empty() {
                    "Off"
                } else {
                    &s.capture.state
                },
                s.capture.fps,
                s.capture.resets
            );
            let _ = writeln!(
                out,
                "Music: {} (restarts {})",
                if s.audio.state.is_empty() {
                    "Off"
                } else {
                    &s.audio.state
                },
                s.audio.restarts
            );
            if !s.override_reason.is_empty() {
                let _ = writeln!(out, "Automation: {}", s.override_reason);
            }
            for d in &s.devices {
                let _ = writeln!(
                    out,
                    "  {} [{:?}] {:.0} Hz{}",
                    d.name,
                    d.state,
                    d.hz,
                    if d.error.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", d.error)
                    }
                );
            }
            for w in &s.warnings {
                let _ = writeln!(out, "Warning: {w}");
            }
        }
        None => {
            let _ = writeln!(out, "Engine: not running");
        }
    }
    for d in &studio.inventory.devices {
        let _ = writeln!(
            out,
            "Device: {} ({}, {:?}, {} LEDs{}) {}",
            d.name,
            d.vendor,
            d.kind,
            d.led_count(),
            if d.experimental { ", experimental" } else { "" },
            d.detail
        );
    }
    let _ = writeln!(
        out,
        "Settings: schema {}, {} profiles, {} app rules, experimental devices {}",
        chroma_core::SCHEMA,
        studio.cfg.profiles.len(),
        studio.cfg.app.rules.len(),
        if studio.cfg.experimental_devices {
            "on"
        } else {
            "off"
        }
    );
    out
}

impl Studio {
    /// Sections below the start-up switch in the Settings drawer.
    pub fn app_settings(&mut self, ui: &mut Ui) {
        self.general_section(ui);
        self.automation_section(ui);
        self.hotkey_section(ui);
        self.devices_section(ui);
        self.community_section(ui);
        self.reset_section(ui);
    }

    fn general_section(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        widgets::section(ui, "General");
        let mut changed = false;
        card(ui, |ui| {
            changed |= switch(ui, "Show tray icon", &mut self.cfg.app.tray_icon);
            widgets::caption(
                ui,
                "The icon next to the clock: lighting on or off, profiles, and quit.",
            );
            changed |= switch(
                ui,
                "Keep lighting on when this window closes",
                &mut self.cfg.app.close_keeps_running,
            );
            widgets::caption(
                ui,
                "Off: closing this window also stops the lighting engine.",
            );
            changed |= switch(ui, "Power saver", &mut self.cfg.power_saver);
            widgets::caption(
                ui,
                "For slower PCs: lighting updates 30 times a second instead of 60 (memory 15 instead of 25). Fast effects look a little less fluid.",
            );
            changed |= switch(
                ui,
                "Turn ASUS board lighting back on",
                &mut self.cfg.asus_board_switch,
            );
            widgets::caption(
                ui,
                "Armoury Crate switches the motherboard's RGB LED setting off when its profile is dark, which keeps the logo and every header dark for any app. When this is on, the engine switches it back on when it starts. The setting is stored in the board and stays on after OpenChroma closes; OpenChroma never switches it off. Takes effect at the next engine start.",
            );
        });
        if changed {
            self.changed();
        }
    }

    fn automation_section(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        widgets::section(ui, "Automation");
        let mut changed = false;
        let app = &mut self.cfg.app;
        card(ui, |ui| {
            if app.automation_paused {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Automation is paused").color(AMBER));
                    if widgets::soft(ui, "Resume").clicked() {
                        app.automation_paused = false;
                        changed = true;
                    }
                });
            }
            changed |= switch(
                ui,
                "Lights off when the display turns off",
                &mut app.off_on_display_off,
            );
            changed |= switch(ui, "Lights off when the PC is locked", &mut app.off_on_lock);
            let mut minutes = app.idle_minutes as f32;
            if widgets::slider(ui, "When idle", &mut minutes, 0.0..=120.0, |v| {
                match v.round() as u32 {
                    0 => "Never".into(),
                    1 => "after 1 minute".into(),
                    m => format!("after {m} minutes"),
                }
            }) {
                app.idle_minutes = minutes.round() as u32;
                changed = true;
            }
            if app.idle_minutes > 0 {
                let options = ["Turn lights off".to_string(), "Dim lights".to_string()];
                let mut pick = usize::from(app.idle_action == IdleAction::Dim);
                if widgets::select(ui, "idle-action", &options, &mut pick) {
                    app.idle_action = if pick == 1 {
                        IdleAction::Dim
                    } else {
                        IdleAction::Off
                    };
                    changed = true;
                }
            }
        });
        ui.add_space(4.0);
        widgets::caption(
            ui,
            "Per-app profiles: while a program is in front, its profile replaces your lighting. Matched by file name only, never stored or sent anywhere.",
        );
        let names: Vec<String> = self.cfg.profiles.keys().cloned().collect();
        let mut remove = None;
        for (i, rule) in self.cfg.app.rules.iter_mut().enumerate() {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&rule.exe)
                            .font(desk::strong(13.5))
                            .color(TEXT),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if widgets::ghost(ui, "Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                });
                let mut pick = names.iter().position(|n| *n == rule.profile).unwrap_or(0);
                if widgets::select(ui, &format!("rule-{i}"), &names, &mut pick)
                    && let Some(name) = names.get(pick)
                {
                    rule.profile = name.clone();
                    changed = true;
                }
                if !names.contains(&rule.profile) {
                    widgets::caption(ui, "That profile no longer exists: pick another.");
                }
            });
        }
        if let Some(i) = remove {
            self.cfg.app.rules.remove(i);
            changed = true;
        }
        if self.cfg.app.rules.len() < MAX_RULES {
            let id = Id::unique("new-rule-exe");
            let mut text: String = ui.data(|d| d.get_temp(id)).unwrap_or_default();
            let mut add = false;
            ui.horizontal(|ui| {
                let field = ui.add_sized(
                    vec2(ui.available_width() - 100.0, 30.0),
                    egui::TextEdit::singleline(&mut text)
                        .hint_text("Program file, e.g. game.exe")
                        .char_limit(120),
                );
                add |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                add |= widgets::soft(ui, "Add rule").clicked();
            });
            let exe = text
                .trim()
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or("")
                .to_string();
            if add && !exe.is_empty() {
                let profile = self
                    .cfg
                    .profiles
                    .keys()
                    .find(|n| **n != self.cfg.active_profile)
                    .unwrap_or(&self.cfg.active_profile)
                    .clone();
                self.cfg.app.rules.push(AppRule { exe, profile });
                text.clear();
                changed = true;
            }
            ui.data_mut(|d| d.insert_temp(id, text));
        }
        if changed {
            self.changed();
        }
    }

    fn hotkey_section(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        widgets::section(ui, "Shortcuts");
        widgets::caption(
            ui,
            "Work anywhere in Windows while OpenChroma runs in the tray. Use Ctrl or Alt with a key.",
        );
        let rec_id = Id::unique("hotkey-recording");
        let mut recording: Option<usize> = ui.data(|d| d.get_temp(rec_id)).flatten();
        let failed = self
            .agent_link
            .agent_status()
            .map(|s| s.failed_hotkeys)
            .unwrap_or_default();
        let mut changed = false;
        let h = &mut self.cfg.app.hotkeys;
        let rows: [(&str, &mut String); 5] = [
            ("Lighting on/off", &mut h.lighting),
            ("Next profile", &mut h.next_profile),
            ("Previous profile", &mut h.previous_profile),
            ("Brighter", &mut h.brighter),
            ("Dimmer", &mut h.dimmer),
        ];
        card(ui, |ui| {
            for (i, (label, text)) in rows.into_iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).font(desk::regular(13.5)).color(TEXT));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !text.is_empty() && widgets::ghost(ui, "Clear").clicked() {
                            text.clear();
                            changed = true;
                        }
                        let live = recording == Some(i);
                        if widgets::soft(ui, if live { "Cancel" } else { "Record" }).clicked() {
                            recording = if live { None } else { Some(i) };
                        }
                        let shown = if live {
                            "Press a shortcut...".to_string()
                        } else if text.is_empty() {
                            "Not set".to_string()
                        } else {
                            text.clone()
                        };
                        ui.label(
                            RichText::new(shown)
                                .font(desk::regular(13.0))
                                .color(if live {
                                    MINT
                                } else if text.is_empty() {
                                    FAINT
                                } else {
                                    MUTED
                                }),
                        );
                    });
                });
                if recording == Some(i) {
                    let pressed = ui.input(|input| {
                        input.events.iter().find_map(|e| match e {
                            egui::Event::Key {
                                key,
                                pressed: true,
                                repeat: false,
                                modifiers,
                                ..
                            } => Some((*key, *modifiers)),
                            _ => None,
                        })
                    });
                    if let Some((key, mods)) = pressed {
                        if key == egui::Key::Escape {
                            recording = None;
                        } else if let Some(bound) = binding(key, mods) {
                            *text = bound;
                            recording = None;
                            changed = true;
                        }
                    }
                }
            }
        });
        for f in &failed {
            ui.horizontal_wrapped(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(16.0, 16.0), egui::Sense::hover());
                desk::icon::warning(ui.painter(), r.center(), 14.0, AMBER);
                ui.label(RichText::new(f).font(desk::regular(12.5)).color(MUTED));
            });
        }
        ui.data_mut(|d| d.insert_temp(rec_id, recording));
        if changed {
            self.changed();
        }
    }

    fn devices_section(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        widgets::section(ui, "Devices");
        let mut changed = false;
        card(ui, |ui| {
            changed |= switch(
                ui,
                "Experimental devices",
                &mut self.cfg.experimental_devices,
            );
            widgets::caption(
                ui,
                "Adds devices whose lighting protocol is documented but not yet tested on that exact model. OpenChroma only sends temporary colour commands, never anything saved to the device.",
            );
        });
        if changed {
            self.changed();
        }
    }

    fn community_section(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        widgets::section(ui, "Community library");
        let mut changed = false;
        let app = &mut self.cfg.app;
        card(ui, |ui| {
            changed |= switch(
                ui,
                "Browse shared effects online",
                &mut app.community_enabled,
            );
            widgets::caption(
                ui,
                "Off by default. While off, OpenChroma never connects to the internet. When on, only the library list and the effects you pick are downloaded; nothing about you or your PC is sent, though the host sees your IP address as with any web request.",
            );
            if app.community_enabled {
                let mut text = app.community_index.clone();
                let field = ui.add(
                    egui::TextEdit::singleline(&mut text)
                        .hint_text(DEFAULT_COMMUNITY_INDEX)
                        .desired_width(f32::INFINITY)
                        .char_limit(400),
                );
                if field.changed() {
                    app.community_index = text.trim().to_string();
                    changed = true;
                }
                widgets::caption(ui, "Library address. Leave empty for the official library.");
            }
        });
        if changed {
            self.changed();
        }
    }

    fn reset_section(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        widgets::section(ui, "Help");
        ui.horizontal_wrapped(|ui| {
            if widgets::soft(ui, "Copy diagnostics")
                .on_hover_text(
                    "Versions, devices and engine health, for a bug report. No personal data.",
                )
                .clicked()
            {
                ui.ctx().copy_text(diagnostics(self));
                self.toast("Diagnostics copied to the clipboard", Tone::Good);
            }
            if widgets::soft(ui, "Reset this profile's look")
                .on_hover_text(
                    "Effect, colours, brightness, speed and on-top layers back to the defaults. Your layout, devices and painted lights stay.",
                )
                .clicked()
            {
                reset_look(&mut self.cfg.scene);
                self.changed();
                self.toast("This profile's look was reset", Tone::Good);
            }
            if widgets::soft(ui, "Show welcome again").clicked() {
                self.cfg.app.first_run_done = false;
                self.changed();
            }
        });
        let confirm_id = Id::unique("confirm-reset");
        let confirm: bool = ui.data(|d| d.get_temp(confirm_id)).unwrap_or(false);
        if !confirm {
            let reset = ui.add(
                egui::Button::new(RichText::new("Restore defaults").color(CORAL))
                    .fill(alpha(CORAL, 0.12))
                    .corner_radius(10)
                    .min_size(vec2(0.0, 30.0)),
            );
            if reset.clicked() {
                ui.data_mut(|d| d.insert_temp(confirm_id, true));
            }
            return;
        }
        card(ui, |ui| {
            widgets::body(
                ui,
                "Reset every profile, layout and setting? A copy of your current settings is kept in the settings folder (settings.<time>.bak.json).",
            );
            ui.horizontal(|ui| {
                if widgets::primary(ui, "Restore defaults").clicked() {
                    ui.data_mut(|d| d.insert_temp(confirm_id, false));
                    self.restore_defaults();
                }
                if widgets::ghost(ui, "Cancel").clicked() {
                    ui.data_mut(|d| d.insert_temp(confirm_id, false));
                }
            });
        });
    }

    fn restore_defaults(&mut self) {
        if !self.demo {
            let dir = chroma_core::home();
            let current = dir.join("settings.json");
            if current.is_file()
                && let Err(e) =
                    std::fs::copy(&current, dir.join(backup_name(chroma_core::now_ms())))
            {
                self.toast(
                    format!("Couldn't keep a copy, nothing was reset: {e}"),
                    Tone::Warn,
                );
                return;
            }
        }
        let mut cfg = Config::default();
        cfg.app.first_run_done = true;
        profiles::ensure(&mut cfg);
        self.cfg = cfg;
        self.selected = None;
        self.rebuild_inventory();
        self.changed();
        self.toast("Defaults restored", Tone::Good);
    }

    /// The one-time welcome card (ADR-025 item 6).
    pub fn first_run(&mut self, ctx: &egui::Context) {
        if self.demo || self.cfg.app.first_run_done {
            return;
        }
        let mut done = false;
        let mut open_settings = false;
        egui::Window::new("welcome")
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .fixed_size(vec2(460.0, 0.0))
            .frame(
                Frame::new()
                    .fill(desk::SURFACE)
                    .corner_radius(18)
                    .inner_margin(Margin::same(24))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 12],
                        blur: 40,
                        spread: 0,
                        color: egui::Color32::from_black_alpha(160),
                    }),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 10.0;
                widgets::title(ui, "Welcome to OpenChroma");
                for (head, text) in [
                    (
                        "Your lights, your PC",
                        "No account, no telemetry. OpenChroma works offline; online sharing stays off unless you turn it on.",
                    ),
                    (
                        "Keeps running in the tray",
                        "Closing this window leaves your lighting on. The icon next to the clock turns it off, switches profiles or quits.",
                    ),
                    (
                        "Arrange your desk",
                        "Drag devices on the canvas so effects flow across them the way they sit on your desk.",
                    ),
                ] {
                    ui.label(RichText::new(head).font(desk::strong(14.5)).color(TEXT));
                    widgets::body(ui, text);
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if widgets::primary(ui, "Get started").clicked() {
                        done = true;
                    }
                    if widgets::soft(ui, "Settings").clicked() {
                        done = true;
                        open_settings = true;
                    }
                });
            });
        if done {
            self.cfg.app.first_run_done = true;
            self.changed();
            if open_settings {
                self.drawer = Some(Drawer::Settings);
            }
        }
    }
}

/// Effect, colours, brightness, speed and on-top layers back to the defaults; layout,
/// per-device settings and painted lights stay (ADR-025 "reset this profile's effect").
pub fn reset_look(scene: &mut chroma_core::Scene) {
    let d = chroma_core::Scene::default();
    scene.effect = d.effect;
    scene.color = d.color;
    scene.accent = d.accent;
    scene.brightness = d.brightness;
    scene.speed = d.speed;
    scene.smoothing_ms = d.smoothing_ms;
    scene.flicker_guard = d.flicker_guard;
    scene.custom = None;
    scene.custom_name.clear();
    scene.overlays.clear();
}

/// `settings.<unix seconds>.bak.json`, so a second reset never overwrites the first copy.
fn backup_name(now_ms: u64) -> String {
    format!("settings.{}.bak.json", now_ms / 1000)
}

#[cfg(test)]
mod tests {
    #[test]
    fn reset_look_keeps_layout_and_paint() {
        let mut scene = chroma_core::Scene {
            effect: chroma_core::Effect::Starlight,
            brightness: 0.3,
            ..Default::default()
        };
        scene.placements.insert("d/p".into(), Default::default());
        let mut dev = chroma_core::DeviceSettings::default();
        dev.led_colors.insert(3, [1, 2, 3]);
        scene.devices.insert("d".into(), dev);
        scene.overlays = chroma_core::effect::builtin(chroma_core::Effect::Starlight)
            .unwrap()
            .layers;
        super::reset_look(&mut scene);
        assert!(
            scene.overlays.is_empty(),
            "on-top layers are part of the look"
        );
        let d = chroma_core::Scene::default();
        assert_eq!((scene.effect, scene.brightness), (d.effect, d.brightness));
        assert!(scene.placements.contains_key("d/p"));
        assert_eq!(scene.devices["d"].led_colors.len(), 1);
        assert_eq!(
            super::backup_name(1_700_000_123_456),
            "settings.1700000123.bak.json"
        );
    }

    use super::*;

    #[test]
    fn recorded_bindings_need_ctrl_or_alt() {
        let ctrl_alt = egui::Modifiers {
            ctrl: true,
            alt: true,
            ..Default::default()
        };
        assert_eq!(
            binding(egui::Key::L, ctrl_alt).as_deref(),
            Some("Ctrl+Alt+L")
        );
        assert_eq!(
            binding(egui::Key::ArrowUp, egui::Modifiers::CTRL).as_deref(),
            Some("Ctrl+Up")
        );
        assert_eq!(
            binding(egui::Key::F9, egui::Modifiers::ALT).as_deref(),
            Some("Alt+F9")
        );
        assert_eq!(binding(egui::Key::L, egui::Modifiers::SHIFT), None);
        assert_eq!(binding(egui::Key::L, egui::Modifiers::NONE), None);
        assert_eq!(binding(egui::Key::Backtick, egui::Modifiers::CTRL), None);
    }
}
