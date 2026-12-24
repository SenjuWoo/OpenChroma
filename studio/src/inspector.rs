//! Right panel: effect gallery, colours and sliders, and the selected device's card.

use crate::{
    app::{
        Paint, PaintTool, RegionDrag, Studio, is_lamparray, kind_label, model_title, state_text,
    },
    desk::{self, BG, FAINT, MINT, MUTED, RAISED, TEXT, alpha, mix},
    editor::{self, LayerDraft},
    gradient_ui::Palette,
    widgets,
};
use chroma_core::{
    DeviceSettings, Effect, GRID_HEIGHT, GRID_WIDTH, Kind, Rgb, Scene,
    effect::{Source, builtin},
    map_point,
};
use eframe::egui::{
    self, Align2, Color32, Frame, Margin, Mesh, Rect, Sense, Shape, Ui, pos2, vec2,
};

fn describe(effect: Effect) -> &'static str {
    match effect {
        Effect::Solid => "One steady colour everywhere.",
        Effect::Breath => "Your colour slowly fades in and out.",
        Effect::Wave => "Two colours roll gently across the desk.",
        Effect::Spectrum => "The full rainbow drifts across your devices.",
        Effect::Aurora => "Soft northern-lights movement between two colours.",
        Effect::Screen => "Lights follow what is on your screen, by position.",
        Effect::Off => "Lights off. Devices stay connected.",
        Effect::Starlight => "Stars twinkle on and off across every LED.",
        Effect::Ripple => "Rings spread from every key you press, with soft rain while idle.",
        Effect::Reactive => "Every key you press lights up and fades out.",
        Effect::Music => "Lights dance to whatever is playing on this PC.",
        Effect::Custom => "Your own layered effect.",
    }
}

impl Studio {
    pub fn inspector(&mut self, ui: &mut egui::Ui, t: f32) {
        egui::Panel::right("inspector")
            .exact_size(356.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(BG).inner_margin(Margin {
                left: 10,
                right: 18,
                top: 4,
                bottom: 18,
            }))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                    )
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 12.0;
                        if self.editor.open {
                            self.editor(ui);
                            return;
                        }
                        if let Some((d, _)) = self.selected_idx() {
                            self.device_card(ui, d);
                        }
                        self.effect_card(ui, t);
                        self.overlay_card(ui);
                    });
            });
    }

    fn effect_card(&mut self, ui: &mut Ui, t: f32) {
        widgets::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            let mut customise = false;
            ui.horizontal(|ui| {
                widgets::section(ui, "Effect");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let custom = self.cfg.scene.effect == Effect::Custom;
                    if widgets::soft(ui, if custom { "Edit layers" } else { "Customise" })
                        .on_hover_text("Open the layer editor on this effect")
                        .clicked()
                    {
                        customise = true;
                    }
                });
            });
            widgets::caption(ui, describe(self.cfg.scene.effect));
            ui.add_space(4.0);
            self.gallery(ui, t);
            ui.add_space(6.0);
            ui.push_id("effect-params", |ui| self.effect_params(ui));
            if customise {
                self.open_editor();
            }
            let effect = self.cfg.scene.effect;
            if !matches!(effect, Effect::Spectrum | Effect::Screen | Effect::Off) {
                let two = !matches!(effect, Effect::Solid | Effect::Breath);
                let mut color = self.cfg.scene.color;
                if colour_row(
                    ui,
                    if two { "Primary colour" } else { "Colour" },
                    &mut color,
                ) {
                    self.cfg.scene.color = color;
                    self.changed();
                }
                if two {
                    let mut accent = self.cfg.scene.accent;
                    if colour_row(ui, "Accent colour", &mut accent) {
                        self.cfg.scene.accent = accent;
                        self.changed();
                    }
                }
                ui.add_space(4.0);
            }
            let mut b = self.cfg.scene.brightness * 100.0;
            if widgets::slider(ui, "Brightness", &mut b, 0.0..=100.0, |v| {
                format!("{v:.0}%")
            }) {
                self.cfg.scene.brightness = (b / 100.0).clamp(0.0, 1.0);
                self.changed();
            }
            if effect != Effect::Screen && !self.cfg.scene.program().is_static() {
                let mut s = self.cfg.scene.speed;
                if widgets::slider(ui, "Speed", &mut s, 0.1..=4.0, |v| format!("{v:.1}x")) {
                    self.cfg.scene.speed = s.clamp(0.1, 4.0);
                    self.changed();
                }
            }
            if self.cfg.scene.programs().needs().screen {
                if effect != Effect::Screen {
                    widgets::section(ui, "Screen colours");
                }
                let mut sm = self.cfg.scene.smoothing_ms as f32;
                if widgets::slider(ui, "Smoothing", &mut sm, 0.0..=500.0, |v| {
                    format!("{v:.0} ms")
                }) {
                    self.cfg.scene.smoothing_ms = sm.round() as u32;
                    self.changed();
                }
                let mut guard = self.cfg.scene.flicker_guard;
                if widgets::row(ui, "Flicker guard", |ui| widgets::toggle(ui, &mut guard))
                    .on_hover_text(
                        "Fades over hard cuts, flashing, quick pulsing and low-fps windows. Ordinary movement stays as quick as Smoothing sets it.",
                    )
                    .changed()
                {
                    self.cfg.scene.flicker_guard = guard;
                    self.changed();
                }
                ui.label(
                    egui::RichText::new("Display")
                        .font(desk::regular(13.5))
                        .color(TEXT),
                );
                let displays = self
                    .status
                    .as_ref()
                    .map(|s| s.displays.clone())
                    .unwrap_or_default();
                if displays.is_empty() {
                    widgets::caption(ui, "Displays are listed once the engine is running.");
                } else {
                    let mut i = self.cfg.scene.display.min(displays.len() - 1);
                    if widgets::select(ui, "display-select", &displays, &mut i)
                        && i != self.cfg.scene.display
                    {
                        self.cfg.scene.display = i;
                        self.changed();
                    }
                }
                if let Some(s) = &self.status
                    && !s.capture.state.is_empty()
                    && s.capture.state != "Running"
                    && s.capture.state != "Off"
                {
                    widgets::caption(ui, format!("Screen capture: {}", s.capture.state));
                }
            }
        });
    }

    fn gallery(&mut self, ui: &mut Ui, t: f32) {
        let gap = 8.0;
        let w = (ui.available_width() - gap) / 2.0;
        let h = 78.0;
        let current = self.cfg.scene.effect;
        let mut picked = None;
        let mut tiles: Vec<Effect> = Effect::ALL.to_vec();
        if self.cfg.scene.custom.is_some() {
            tiles.push(Effect::Custom);
        }
        for row in tiles.chunks(2) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for &effect in row {
                    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
                    let id = resp.id;
                    let hot = ui.ctx().animate_bool_responsive(id, resp.hovered());
                    let sel =
                        ui.ctx()
                            .animate_bool_with_time(id.with("sel"), effect == current, 0.18);
                    let animated = if effect == Effect::Custom {
                        !self.cfg.scene.program().is_static()
                    } else {
                        effect.animated()
                    };
                    let live = animated && (resp.hovered() || effect == current);
                    if live && self.cfg.enabled {
                        self.animating |= resp.hovered();
                    }
                    let p = ui.painter();
                    p.rect_filled(rect, 12, mix(RAISED, desk::CONTROL, hot * 0.6));
                    let preview = Rect::from_min_max(
                        rect.min + vec2(5.0, 5.0),
                        pos2(rect.right() - 5.0, rect.bottom() - 26.0),
                    );
                    let time = if live { t } else { 1.3 };
                    self.preview(p, preview, effect, time);
                    if effect == Effect::Off {
                        desk::icon::power(p, preview.center(), 18.0, FAINT);
                    }
                    let label =
                        if effect == Effect::Custom && !self.cfg.scene.custom_name.is_empty() {
                            self.cfg.scene.custom_name.clone()
                        } else {
                            effect.label().to_string()
                        };
                    let color = mix(MUTED, TEXT, sel.max(hot));
                    let label = widgets::one_line(
                        p,
                        label,
                        if effect == current {
                            desk::strong(12.5)
                        } else {
                            desk::regular(12.5)
                        },
                        color,
                        rect.width() - 30.0,
                    );
                    p.galley(
                        pos2(
                            rect.left() + 10.0,
                            rect.bottom() - 13.0 - label.size().y / 2.0,
                        ),
                        label,
                        color,
                    );
                    if sel > 0.0 {
                        p.rect_stroke(
                            rect,
                            12,
                            desk::line(1.6, alpha(MINT, sel)),
                            egui::StrokeKind::Inside,
                        );
                        p.circle_filled(
                            pos2(rect.right() - 12.0, rect.bottom() - 13.0),
                            3.0,
                            alpha(MINT, sel),
                        );
                    }
                    if resp.clicked() {
                        picked = Some(effect);
                    }
                }
            });
        }
        if let Some(e) = picked
            && e != self.cfg.scene.effect
        {
            self.cfg.scene.effect = e;
            self.changed();
        }
    }

    /// Small live preview of an effect using the current colours.
    fn preview(&self, p: &egui::Painter, rect: Rect, effect: Effect, t: f32) {
        let s = &self.cfg.scene;
        let scene = Scene {
            effect,
            color: s.color,
            accent: s.accent,
            brightness: 1.0,
            speed: s.speed,
            custom: s.custom.clone(),
            ..Scene::default()
        };
        self.preview_scene(p, rect, &scene, t, RAISED);
    }

    /// Paints `scene` into `rect` as a soft 14 x 4 mesh (gallery tiles, library cards);
    /// the top corners are rounded into `mask`.
    pub fn preview_scene(
        &self,
        p: &egui::Painter,
        rect: Rect,
        scene: &Scene,
        t: f32,
        mask: Color32,
    ) {
        let program = scene.program();
        let grid: &[Rgb] = if self.grid.is_empty() {
            &self.preview_grid
        } else {
            &self.grid
        };
        let now = chroma_core::now_ms();
        let demo_keys = if program.needs().keys {
            demo_keys(now)
        } else {
            Vec::new()
        };
        let frame = chroma_core::Frame {
            grid,
            keys: &demo_keys,
            ..chroma_core::Frame::at(t, now)
        };
        const COLS: u32 = 14;
        const ROWS: u32 = 4;
        let mut mesh = Mesh::default();
        let base = Color32::from_rgb(14, 18, 25);
        for y in 0..=ROWS {
            for x in 0..=COLS {
                let u = x as f32 / COLS as f32;
                let v = y as f32 / ROWS as f32;
                let c = desk::rgb(scene.shade(&program, u, 0.2 + v * 0.6, &frame));
                mesh.colored_vertex(
                    rect.min + vec2(u * rect.width(), v * rect.height()),
                    mix(base, c, 0.85),
                );
            }
        }
        let w = COLS + 1;
        for y in 0..ROWS {
            for x in 0..COLS {
                let i = y * w + x;
                mesh.add_triangle(i, i + 1, i + w);
                mesh.add_triangle(i + 1, i + w + 1, i + w);
            }
        }
        p.add(Shape::mesh(mesh));
        // Round the preview's top corners into the card.
        desk::corner_masks(p, rect, 8.0, mask);
    }

    /// Quick parameters for the effects where they matter (starlight, ripple, music),
    /// and the colours of the first key, ring, star, breathing or music layer: one
    /// colour, rainbow or a gradient. Changing one edits a custom copy of the effect.
    fn effect_params(&mut self, ui: &mut Ui) {
        let scene = &self.cfg.scene;
        let def = match scene.effect {
            Effect::Custom => scene.custom.clone(),
            e => builtin(e),
        };
        let Some(mut def) = def else {
            return;
        };
        let before = def.clone();
        let (mut sparkle, mut ripple, mut audio) = (false, false, false);
        for layer in &mut def.layers {
            match &mut layer.source {
                Source::Sparkle { density, rate, .. } if !sparkle => {
                    sparkle = true;
                    let mut d = *density * 100.0;
                    if widgets::slider(ui, "Star density", &mut d, 0.0..=100.0, |v| {
                        format!("{v:.0}%")
                    }) {
                        *density = (d / 100.0).clamp(0.0, 1.0);
                    }
                    widgets::slider(ui, "Twinkle rate", rate, 0.05..=10.0, |v| {
                        format!("{v:.2}/s")
                    });
                    *rate = rate.clamp(0.05, 10.0);
                }
                Source::Ripple {
                    width, speed, rain, ..
                } if !ripple => {
                    ripple = true;
                    widgets::slider(ui, "Ring speed", speed, 0.05..=3.0, |v| format!("{v:.2}"));
                    *speed = speed.clamp(0.05, 3.0);
                    widgets::slider(ui, "Ring width", width, 0.005..=0.3, |v| format!("{v:.3}"));
                    *width = width.clamp(0.005, 0.3);
                    widgets::slider(ui, "Rain while idle", rain, 0.0..=10.0, |v| {
                        if v < 0.005 {
                            "none".into()
                        } else {
                            format!("{v:.1}/s")
                        }
                    });
                    *rain = rain.clamp(0.0, 10.0);
                }
                Source::Audio { sensitivity, .. } if !audio => {
                    audio = true;
                    widgets::slider(ui, "Sensitivity", sensitivity, 0.1..=4.0, |v| {
                        format!("{v:.1}x")
                    });
                    *sensitivity = sensitivity.clamp(0.1, 4.0);
                }
                _ => {}
            }
        }
        let mut pal = Palette {
            scene: (self.cfg.scene.color, self.cfg.scene.accent),
            saved: &mut self.cfg.gradients,
            saved_changed: false,
        };
        if let Some(layer) = def
            .layers
            .iter_mut()
            .find(|l| LayerDraft::from_layer(l).takes_gradient())
        {
            let mut d = LayerDraft::from_layer(layer);
            let was = d.clone();
            ui.push_id("effect-colours", |ui| editor::colours(ui, &mut d, &mut pal));
            if d != was {
                layer.source = d.to_layer().source;
            }
        }
        let saved_changed = pal.saved_changed;
        let apply = def != before && def.validate().is_ok();
        if saved_changed && !apply {
            self.changed();
        }
        if apply {
            let scene = &mut self.cfg.scene;
            if scene.effect != Effect::Custom {
                scene.custom_name = format!("{} (custom)", scene.effect.label());
                scene.effect = Effect::Custom;
            }
            scene.custom = Some(def);
            self.changed();
        }
    }

    fn device_card(&mut self, ui: &mut Ui, d: usize) {
        let dev = self.inventory.devices[d].clone();
        let mut settings = self.cfg.scene.device_settings(&dev.key);
        let before = settings.clone();
        let mut close = false;
        let mut reset_part = false;
        let mut renamed = false;
        let title = self.device_title(&dev);
        if self
            .name_edit
            .as_ref()
            .is_none_or(|(key, _)| *key != dev.key)
        {
            let stored = self.cfg.device_names.get(&dev.key).cloned();
            self.name_edit = Some((dev.key.clone(), stored.unwrap_or_default()));
        }
        widgets::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.label(
                        egui::RichText::new(&title)
                            .font(desk::strong(16.0))
                            .color(TEXT),
                    );
                    let state = self
                        .device_status(&dev.key)
                        .map_or("Waiting for the engine", |s| state_text(s.state));
                    widgets::caption(
                        ui,
                        format!("{} lights  ·  {}", dev.led_count(), state),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if widgets::icon_button(ui, 28.0, false, |p, c, col| {
                        desk::icon::close(p, c, 18.0, col)
                    })
                    .on_hover_text("Close (Esc)")
                    .clicked()
                    {
                        close = true;
                    }
                });
            });
            if dev.experimental {
                widgets::badge_ui(ui, "Experimental");
                widgets::caption(ui, EXPERIMENTAL_NOTE);
            }
            if is_lamparray(&dev) {
                widgets::caption(
                    ui,
                    format!(
                        "{}  ·  HID LampArray, the standard Windows lighting protocol. Its light layout comes from the device.",
                        kind_label(dev.kind)
                    ),
                );
            }
            ui.add_space(2.0);
            if let Some((_, text)) = self.name_edit.as_mut() {
                let edit = widgets::row(ui, "Name", |ui| {
                    ui.add(
                        egui::TextEdit::singleline(text)
                            .hint_text(egui::RichText::new(model_title(&dev)).color(FAINT))
                            .char_limit(chroma_core::MAX_DEVICE_NAME)
                            .desired_width(190.0),
                    )
                });
                match chroma_core::check_device_name(text.trim()) {
                    Err(e) => {
                        ui.label(
                            egui::RichText::new(e)
                                .font(desk::regular(12.0))
                                .color(desk::CORAL),
                        );
                    }
                    Ok(()) if edit.changed() => {
                        renamed = self
                            .cfg
                            .set_device_name(&dev.key, text)
                            .unwrap_or(false);
                    }
                    Ok(()) => {}
                }
            }
            widgets::row(ui, "Use OpenChroma lighting", |ui| {
                widgets::toggle(ui, &mut settings.enabled)
            });
            ui.add_enabled_ui(settings.enabled, |ui| {
                let mut b = settings.brightness * 100.0;
                if widgets::slider(ui, "Device brightness", &mut b, 0.0..=100.0, |v| {
                    format!("{v:.0}%")
                }) {
                    settings.brightness = (b / 100.0).clamp(0.0, 1.0);
                }
                let mut own = settings.color_override.is_some();
                widgets::row(ui, "Own colour", |ui| widgets::toggle(ui, &mut own));
                if own {
                    let mut c = settings.color_override.unwrap_or(self.cfg.scene.color);
                    ui.horizontal(|ui| {
                        widgets::color_well(ui, &mut c);
                        widgets::swatches(ui, &mut c);
                    });
                    settings.color_override = Some(c);
                } else {
                    settings.color_override = None;
                }
                let others: Vec<(String, String)> = self
                    .inventory
                    .devices
                    .iter()
                    .filter(|o| o.key != dev.key)
                    .map(|o| (o.key.clone(), self.cfg.device_name(o).to_owned()))
                    .collect();
                let main = (
                    self.cfg.scene.effect,
                    self.cfg.scene.color,
                    self.cfg.scene.accent,
                );
                let custom = self
                    .cfg
                    .scene
                    .custom
                    .clone()
                    .map(|d| (d, self.cfg.scene.custom_name.clone()));
                look_section(ui, main, custom, &mut settings.look);
                let led_by = settings.follow.clone();
                follow_row(ui, &others, &mut settings.follow);
                // A leader is found by its saved places, so pin it where it is now.
                if settings.follow != led_by
                    && let Some(leader) = settings.follow.as_deref()
                    && let Some(o) = self.inventory.devices.iter().find(|o| o.key == leader)
                {
                    for p in &o.parts {
                        self.cfg
                            .scene
                            .placements
                            .entry(Scene::placement_key(&o.key, &p.key))
                            .or_insert(p.home);
                    }
                }
                balance_section(ui, &mut settings.balance);
                self.paint_section(ui, &dev.key, &mut settings);
                let adjustable: Vec<_> = dev.parts.iter().filter(|p| p.adjustable).collect();
                // 12 V RGB headers: one colour per header, but fans differ in how
                // their red, green and blue wires are ordered.
                let fixed: Vec<_> = dev
                    .parts
                    .iter()
                    .filter(|p| !p.adjustable && p.kind == Kind::Strip)
                    .collect();
                if !fixed.is_empty() {
                    ui.add_space(4.0);
                    widgets::section(ui, "12 V RGB headers");
                    for part in fixed {
                        widgets::caption(ui, &part.name);
                        crate::components_ui::color_order_row(ui, &part.key, &mut settings);
                    }
                }
                if !adjustable.is_empty() {
                    ui.add_space(4.0);
                    widgets::section(ui, "Fans and strips");
                    widgets::caption(
                        ui,
                        "Add what is plugged into each header, in chain order: fans show as rings on the desk. Or just set the LED count.",
                    );
                    // Every light on the desk, as "<device>/<part>" with a label.
                    let targets: Vec<(String, String, chroma_core::Placement)> = self
                        .inventory
                        .devices
                        .iter()
                        .flat_map(|o| {
                            o.parts.iter().map(move |p| (o, p))
                        })
                        .map(|(o, p)| {
                            (
                                Scene::placement_key(&o.key, &p.key),
                                self.part_label(o, p),
                                p.home,
                            )
                        })
                        .collect();
                    for part in adjustable {
                        crate::components_ui::header(
                            ui,
                            &part.key,
                            &part.name,
                            part.points.len() as u16,
                            &mut settings,
                        );
                        let own = Scene::placement_key(&dev.key, &part.key);
                        if let Some((target, home)) =
                            part_follow_row(ui, &part.key, &own, &targets, &mut settings.part_follow)
                        {
                            // A part of another device is found by its saved place, so
                            // pin it where it is now (no visible change).
                            if !target.starts_with(&format!("{}/", dev.key)) {
                                self.cfg.scene.placements.entry(target).or_insert(home);
                            }
                        }
                    }
                }
            });
            if self.cfg.scene.effect_on(&dev.key) == Effect::Screen && dev.kind == Kind::Speaker {
                ui.add_space(4.0);
                widgets::section(ui, "Screen areas");
                widgets::caption(
                    ui,
                    "Choose which part of the screen each light follows. Drag a box to move it, its corner to resize.",
                );
                self.region_editor(ui, d, &mut settings);
                if !settings.screen_regions.is_empty()
                    && widgets::ghost(ui, "Use automatic areas").clicked()
                {
                    settings.screen_regions.clear();
                }
            }
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if let Some((sd, sp)) = self.selected_idx()
                    && sd == d
                {
                    let part = &dev.parts[sp];
                    let label = self.part_label(&dev, part);
                    let custom = self.cfg.scene.placements.contains_key(
                        &Scene::placement_key(&dev.key, &part.key),
                    );
                    if custom
                        && widgets::ghost(ui, "Reset position")
                            .on_hover_text(format!("Put {label} back where it started"))
                            .clicked()
                    {
                        reset_part = true;
                    }
                }
            });
            // Its own line: beside the button, a long detail ran into it.
            widgets::caption(ui, &dev.detail);
        });
        if close {
            self.selected = None;
        }
        if !settings.enabled && self.paint.as_ref().is_some_and(|p| p.device == dev.key) {
            self.paint = None;
        }
        if renamed {
            self.changed();
        }
        if reset_part && let Some((_, sp)) = self.selected_idx() {
            let key = Scene::placement_key(&dev.key, &dev.parts[sp].key);
            self.cfg.scene.placements.remove(&key);
            self.changed();
        }
        if settings != before {
            let lengths_changed = settings.strip_lengths != before.strip_lengths;
            if settings == DeviceSettings::default() {
                self.cfg.scene.devices.remove(&dev.key);
            } else {
                self.cfg.scene.devices.insert(dev.key.clone(), settings);
            }
            if lengths_changed {
                self.rebuild_inventory();
            }
            self.changed();
        }
    }

    /// "Paint LEDs": the toggle, brush colour and tools while painting, and a way to
    /// clear the paint at any time.
    fn paint_section(&mut self, ui: &mut Ui, key: &str, settings: &mut DeviceSettings) {
        let was = self.paint.as_ref().is_some_and(|p| p.device == key);
        let mut painting = was;
        widgets::row(ui, "Paint LEDs", |ui| widgets::toggle(ui, &mut painting))
            .on_hover_text("Give single lights their own colour on top of the effect");
        if painting != was {
            let color = settings.color_override.unwrap_or(self.cfg.scene.color);
            self.paint = painting.then(|| Paint::new(key.to_string(), color));
        }
        if let Some(paint) = self.paint.as_mut().filter(|_| painting) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                widgets::color_well(ui, &mut paint.color);
                ui.add_space(4.0);
                for (tool, label, hint) in [
                    (PaintTool::Brush, "Brush", "Paint lights in this colour"),
                    (
                        PaintTool::Eraser,
                        "Eraser",
                        "Clear lights back to the effect",
                    ),
                    (
                        PaintTool::Pick,
                        "Pick up",
                        "Take the colour of the next light you click",
                    ),
                ] {
                    if tool_button(ui, label, paint.tool == tool)
                        .on_hover_text(hint)
                        .clicked()
                    {
                        paint.tool = tool;
                    }
                }
            });
            if widgets::swatches(ui, &mut paint.color) && paint.tool == PaintTool::Pick {
                paint.tool = PaintTool::Brush;
            }
            widgets::caption(
                ui,
                "Click or drag over this device's lights on the desk. Right-click clears a light, Alt-click picks up its colour.",
            );
            if self.cfg.scene.effect == Effect::Off {
                widgets::caption(ui, "Painted lights stay dark while the effect is Off.");
            }
        }
        let painted = settings.led_colors.len();
        if painted > 0 {
            ui.horizontal(|ui| {
                widgets::caption(
                    ui,
                    match painted {
                        1 => "1 light painted".to_string(),
                        n => format!("{n} lights painted"),
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::ghost(ui, "Clear paint")
                        .on_hover_text("Every light follows the effect again")
                        .clicked()
                    {
                        settings.led_colors.clear();
                    }
                });
            });
        }
    }

    /// Mini display showing the screen grid with one box per LED of the device.
    fn region_editor(&mut self, ui: &mut Ui, d: usize, settings: &mut DeviceSettings) {
        let w = ui.available_width();
        let h = w * 9.0 / 16.0;
        let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click_and_drag());
        let dev = &self.inventory.devices[d];
        // Current areas: explicit ones, else the automatic area around the LED.
        let mut boxes: Vec<(u32, [f32; 4], bool)> = Vec::new();
        let mut index = 0u32;
        for (p, part) in dev.parts.iter().enumerate() {
            let place = self.placement(d, p);
            for &pt in &part.points {
                let r = match settings.screen_regions.get(&index) {
                    Some(&r) => (r, true),
                    None => {
                        let [x, y] = map_point(place, part.extent, pt);
                        let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
                        let s = part.spread;
                        (
                            [
                                (x - s[0]).max(0.0),
                                (y - s[1]).max(0.0),
                                (x + s[0]).min(1.0),
                                (y + s[1]).min(1.0),
                            ],
                            false,
                        )
                    }
                };
                boxes.push((index, r.0, r.1));
                index += 1;
            }
        }
        let to_px = |r: [f32; 4]| {
            Rect::from_min_max(
                pos2(rect.left() + r[0] * w, rect.top() + r[1] * h),
                pos2(rect.left() + r[2] * w, rect.top() + r[3] * h),
            )
        };
        let frac = |p: egui::Pos2| [(p.x - rect.left()) / w, (p.y - rect.top()) / h];

        if resp.drag_started()
            && let Some(o) = ui.input(|i| i.pointer.press_origin())
        {
            let hit = boxes.iter().rev().find_map(|&(i, r, _)| {
                let pr = to_px(r);
                if pr.right_bottom().distance(o) < 12.0 {
                    Some((i, true, r))
                } else if pr.contains(o) {
                    Some((i, false, r))
                } else {
                    None
                }
            });
            self.region_drag = hit.map(|(led, resize, r)| {
                let f = frac(o);
                RegionDrag {
                    led,
                    resize,
                    grab: if resize {
                        [r[2] - f[0], r[3] - f[1]]
                    } else {
                        [r[0] - f[0], r[1] - f[1]]
                    },
                }
            });
        }
        if resp.dragged()
            && let (Some(drag), Some(pos)) = (self.region_drag, resp.interact_pointer_pos())
            && let Some(&(_, r, _)) = boxes.iter().find(|b| b.0 == drag.led)
        {
            let f = frac(pos);
            let min = 0.04;
            let next = if drag.resize {
                let x1 = (f[0] + drag.grab[0]).clamp(r[0] + min, 1.0);
                let y1 = (f[1] + drag.grab[1]).clamp(r[1] + min, 1.0);
                [r[0], r[1], x1, y1]
            } else {
                let (bw, bh) = (r[2] - r[0], r[3] - r[1]);
                let x0 = (f[0] + drag.grab[0]).clamp(0.0, 1.0 - bw);
                let y0 = (f[1] + drag.grab[1]).clamp(0.0, 1.0 - bh);
                [x0, y0, x0 + bw, y0 + bh]
            };
            let next = next.map(|v| v.clamp(0.0, 1.0));
            if next[0] < next[2] && next[1] < next[3] {
                settings.screen_regions.insert(drag.led, next);
            }
            self.animating = true;
        }
        if resp.drag_stopped() {
            self.region_drag = None;
        }

        // Paint the screen thumbnail from the grid.
        let p = ui.painter_at(rect);
        let grid: &[Rgb] = if self.grid.is_empty() {
            &self.preview_grid
        } else {
            &self.grid
        };
        let mut mesh = Mesh::default();
        let (cw, ch) = (w / GRID_WIDTH as f32, h / GRID_HEIGHT as f32);
        for (i, c) in grid.iter().enumerate().take(GRID_WIDTH * GRID_HEIGHT) {
            let (x, y) = ((i % GRID_WIDTH) as f32, (i / GRID_WIDTH) as f32);
            mesh.add_colored_rect(
                Rect::from_min_size(
                    pos2(rect.left() + x * cw, rect.top() + y * ch),
                    vec2(cw + 0.5, ch + 0.5),
                ),
                mix(desk::rgb(*c), Color32::BLACK, 0.35),
            );
        }
        p.add(Shape::mesh(mesh));
        desk::corner_masks(&p, rect, 10.0, desk::SURFACE);
        let colors = self.colors.get(d);
        for &(i, r, explicit) in &boxes {
            let pr = to_px(r);
            let led = colors
                .and_then(|c| c.get(i as usize))
                .copied()
                .map(desk::rgb)
                .unwrap_or(MINT);
            let active = self.region_drag.is_some_and(|g| g.led == i);
            let edge = mix(led, Color32::WHITE, 0.35);
            p.rect_filled(pr, 6, alpha(led, if active { 0.35 } else { 0.18 }));
            if explicit {
                p.rect_stroke(pr, 6, desk::line(1.6, edge), egui::StrokeKind::Inside);
            } else {
                let pts = [
                    pr.left_top(),
                    pr.right_top(),
                    pr.right_bottom(),
                    pr.left_bottom(),
                    pr.left_top(),
                ];
                p.extend(Shape::dashed_line(&pts, desk::line(1.2, edge), 4.0, 3.0));
            }
            p.circle_filled(pr.right_bottom() - vec2(3.0, 3.0), 3.5, edge);
            p.text(
                pr.left_top() + vec2(6.0, 4.0),
                Align2::LEFT_TOP,
                format!("{}", i + 1),
                desk::strong(11.5),
                TEXT,
            );
        }
        if let Some(pos) = resp.hover_pos()
            && boxes
                .iter()
                .any(|&(_, r, _)| to_px(r).right_bottom().distance(pos) < 12.0)
        {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeNwSe);
        }
    }
}

/// Shown on devices driven by an experimental row (ADR-024).
pub const EXPERIMENTAL_NOTE: &str = "Support for this model is new and untested. If it works or misbehaves, please report it on the project page.";

/// "Effect on this device": an effect of its own instead of the main one, with its own
/// colours and speed, and the main on-top layers kept or not.
fn look_section(
    ui: &mut Ui,
    (main, color, accent): (Effect, Rgb, Rgb),
    custom: Option<(chroma_core::EffectDef, String)>,
    look: &mut Option<chroma_core::DeviceLook>,
) {
    ui.add_space(4.0);
    widgets::section(ui, "Effect on this device");
    let custom_label = |name: &str| {
        if name.is_empty() {
            "Your custom effect".to_owned()
        } else {
            name.to_owned()
        }
    };
    let current = match look {
        None => format!("Main effect ({})", main.label()),
        Some(l) if l.effect == Effect::Custom => custom_label(&l.custom_name),
        Some(l) => l.effect.label().to_owned(),
    };
    widgets::row(ui, "Plays", |ui| {
        egui::ComboBox::from_id_salt("device-look")
            .selected_text(current)
            .width(170.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(look.is_none(), format!("Main effect ({})", main.label()))
                    .clicked()
                {
                    *look = None;
                }
                for effect in Effect::ALL.into_iter().filter(|e| *e != Effect::Off) {
                    let on = look.as_ref().is_some_and(|l| l.effect == effect);
                    if ui.selectable_label(on, effect.label()).clicked() {
                        let l = look.get_or_insert_with(|| chroma_core::DeviceLook {
                            color,
                            accent,
                            ..Default::default()
                        });
                        l.effect = effect;
                        l.custom = None;
                        l.custom_name.clear();
                    }
                }
                if let Some((def, name)) = &custom {
                    let on = look.as_ref().is_some_and(|l| l.effect == Effect::Custom);
                    if ui.selectable_label(on, custom_label(name)).clicked() {
                        let l = look.get_or_insert_with(|| chroma_core::DeviceLook {
                            color,
                            accent,
                            ..Default::default()
                        });
                        l.effect = Effect::Custom;
                        l.custom = Some(def.clone());
                        l.custom_name = name.clone();
                    }
                }
            })
            .response
            .on_hover_text("Give this device its own effect, for example speakers on screen ambience while everything else plays aurora.")
    });
    let Some(l) = look else {
        return;
    };
    if l.effect != Effect::Screen {
        colour_row(ui, "Primary colour", &mut l.color);
        colour_row(ui, "Accent colour", &mut l.accent);
    }
    if l.effect.animated() || l.effect == Effect::Custom {
        widgets::slider(ui, "Speed", &mut l.speed, 0.1..=4.0, |v| format!("{v:.1}x"));
    }
    widgets::row(ui, "On-top layers too", |ui| {
        widgets::toggle(ui, &mut l.on_top)
    })
    .on_hover_text(
        "Play the main on-top layers (key ripples, a soft key light) over this device's effect.",
    );
}

/// "Same colours as": the device samples the effect where another device sits, so
/// side-by-side parts (memory sticks, fans) change together instead of in a wave.
fn follow_row(ui: &mut Ui, others: &[(String, String)], follow: &mut Option<String>) {
    let current = follow
        .as_deref()
        .and_then(|k| others.iter().find(|(key, _)| key == k))
        .map_or("Its own place", |(_, name)| name.as_str())
        .to_owned();
    widgets::row(ui, "Same colours as", |ui| {
        egui::ComboBox::from_id_salt("follow")
            .selected_text(current)
            .width(170.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(follow, None, "Its own place");
                for (key, name) in others {
                    ui.selectable_value(follow, Some(key.clone()), name);
                }
            })
            .response
            .on_hover_text(
                "Show exactly the same colours as another device, wherever this one sits on the desk.",
            )
    });
}

/// "Same colours as" for one fan or strip header: it shows the colours of another
/// light's spot, e.g. fans matching the board logo or a memory stick. Returns the newly
/// picked target and its starting place.
fn part_follow_row(
    ui: &mut Ui,
    part: &str,
    own: &str,
    targets: &[(String, String, chroma_core::Placement)],
    follow: &mut std::collections::BTreeMap<String, String>,
) -> Option<(String, chroma_core::Placement)> {
    let current = follow
        .get(part)
        .and_then(|t| targets.iter().find(|(key, _, _)| key == t))
        .map_or("Its own place", |(_, name, _)| name.as_str())
        .to_owned();
    let mut picked = None;
    widgets::row(ui, "Same colours as", |ui| {
        egui::ComboBox::from_id_salt(("part-follow", part))
            .selected_text(current)
            .width(170.0)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(!follow.contains_key(part), "Its own place")
                    .clicked()
                {
                    follow.remove(part);
                }
                for (key, name, home) in targets.iter().filter(|(key, _, _)| key != own) {
                    let on = follow.get(part) == Some(key);
                    if ui.selectable_label(on, name).clicked() && !on {
                        follow.insert(part.to_owned(), key.clone());
                        picked = Some((key.clone(), *home));
                    }
                }
            })
            .response
            .on_hover_text(
                "Show the same colours as another light, for example fans matching the board logo.",
            )
    });
    picked
}

/// Per-device red, green and blue gains, for LEDs whose colours drift from the rest.
fn balance_section(ui: &mut Ui, balance: &mut [f32; 3]) {
    ui.add_space(4.0);
    widgets::section(ui, "Colour balance");
    widgets::caption(
        ui,
        "If this device shows colours differently from the others (too green, too pink), lower the colour it shows too much of.",
    );
    for (gain, label) in balance.iter_mut().zip(["Red", "Green", "Blue"]) {
        let mut percent = *gain * 100.0;
        if widgets::slider(ui, label, &mut percent, 0.0..=100.0, |v| format!("{v:.0}%")) {
            *gain = (percent / 100.0).clamp(0.0, 1.0);
        }
    }
    if *balance != chroma_core::NEUTRAL_BALANCE
        && widgets::ghost(ui, "Reset colour balance").clicked()
    {
        *balance = chroma_core::NEUTRAL_BALANCE;
    }
}

/// Small toggle-style button for the paint tools.
fn tool_button(ui: &mut Ui, text: &str, active: bool) -> egui::Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(text)
                .font(desk::regular(13.0))
                .color(if active { MINT } else { MUTED }),
        )
        .fill(if active {
            desk::MINT_DEEP
        } else {
            desk::CONTROL
        })
        .corner_radius(10)
        .min_size(vec2(0.0, 28.0)),
    )
}

/// Label, colour well and swatches for one scene colour.
pub fn colour_row(ui: &mut Ui, label: &str, color: &mut Rgb) -> bool {
    let mut changed = false;
    widgets::row(ui, label, |ui| {
        changed |= widgets::color_well(ui, color);
    });
    changed |= widgets::swatches(ui, color);
    changed
}

/// Simulated typing for previews of key-driven effects: a press every 450 ms at a
/// stable pseudo-random spot.
pub fn demo_keys(now_ms: u64) -> Vec<chroma_core::KeyEvent> {
    const EVERY: u64 = 450;
    let slot = now_ms / EVERY;
    (0..6)
        .filter_map(|i| slot.checked_sub(i))
        .map(|s| {
            let h = chroma_core::effect::hash(s as u32);
            chroma_core::KeyEvent {
                at_ms: s * EVERY,
                x: 0.1 + 0.8 * (h & 0xFFFF) as f32 / 65535.0,
                y: 0.25 + 0.5 * (h >> 16) as f32 / 65535.0,
            }
        })
        .collect()
}
