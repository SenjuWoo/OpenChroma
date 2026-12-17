//! "On top" card: up to `MAX_OVERLAYS` layers drawn over whatever effect is chosen, so
//! key ripples, key glow, starlight or music can be stacked on any effect and keep
//! playing when the effect changes. Each layer uses the layer editor's controls.

use crate::{
    app::Studio,
    desk::{self, MINT, alpha},
    editor::{self, LayerDraft, LayerOp, SourceKind},
    gradient_ui::{self, Palette},
    widgets,
};
use chroma_core::{
    Effect,
    effect::{AudioMode, Axis, Blend, ColorBy, Layer, MAX_LAYERS, MAX_OVERLAYS, Paint, builtin},
};
use eframe::egui::{self, Frame, Margin, Ui};

#[derive(Default)]
pub struct OverlayState {
    drafts: Vec<LayerDraft>,
    /// The scene overlays the drafts were last built from or written to.
    synced: Vec<Layer>,
    selected: Option<usize>,
}

/// Quick-add choices: a label and the layer it adds. Each one blends so that its dark
/// parts leave the effect underneath visible.
fn presets() -> [(&'static str, LayerDraft); 9] {
    let base = LayerDraft {
        blend: Blend::Add,
        background: Paint::Rgb([0, 0, 0]),
        ..LayerDraft::default()
    };
    [
        (
            "Key ripples",
            LayerDraft {
                kind: SourceKind::Ripple,
                color: Paint::Accent,
                rain: 0.0,
                ..base.clone()
            },
        ),
        (
            "Key glow",
            LayerDraft {
                kind: SourceKind::Reactive,
                color: Paint::Rgb([255, 255, 255]),
                life: 0.9,
                ..base.clone()
            },
        ),
        (
            "Gradient keys",
            LayerDraft {
                kind: SourceKind::Reactive,
                gradient_on: true,
                stops: gradient_ui::preset("Sunset"),
                color_by: ColorBy::Progress,
                life: 1.2,
                ..base.clone()
            },
        ),
        (
            "Gradient ripples",
            LayerDraft {
                kind: SourceKind::Ripple,
                gradient_on: true,
                stops: gradient_ui::preset("Synthwave"),
                color_by: ColorBy::Progress,
                rain: 0.0,
                ..base.clone()
            },
        ),
        (
            "Rainbow keys",
            LayerDraft {
                kind: SourceKind::Reactive,
                rainbow: true,
                life: 1.2,
                ..base.clone()
            },
        ),
        (
            "Starlight",
            LayerDraft {
                kind: SourceKind::Sparkle,
                color: Paint::Rgb([255, 255, 255]),
                density: 0.18,
                blend: Blend::Lighten,
                ..base.clone()
            },
        ),
        (
            "Music pulse",
            LayerDraft {
                kind: SourceKind::Audio,
                mode: AudioMode::Level,
                axis: Axis::Radius,
                color: Paint::Accent,
                accent: Paint::Primary,
                opacity: 0.8,
                ..base.clone()
            },
        ),
        (
            "Breathing glow",
            LayerDraft {
                kind: SourceKind::Breath,
                color: Paint::Accent,
                period: 4.0,
                opacity: 0.4,
                ..base.clone()
            },
        ),
        (
            // A faint white floor on the keyboard so keys stay readable under dark
            // effects such as screen ambience.
            "Soft key light",
            LayerDraft {
                kind: SourceKind::Solid,
                color: Paint::Rgb([255, 255, 255]),
                blend: Blend::Lighten,
                opacity: 0.18,
                kinds: vec![chroma_core::Kind::Keyboard],
                ..base
            },
        ),
    ]
}

impl Studio {
    pub fn overlay_card(&mut self, ui: &mut Ui) {
        if self.cfg.scene.overlays != self.overlays.synced {
            self.overlays.drafts = self
                .cfg
                .scene
                .overlays
                .iter()
                .map(LayerDraft::from_layer)
                .collect();
            self.overlays.synced = self.cfg.scene.overlays.clone();
            // Changed outside this card (profile switch, reset, fold): nothing expanded.
            self.overlays.selected = None;
        }
        let before = self.overlays.drafts.clone();
        let base_len = self.base_len();
        let effect = self.cfg.scene.effect;
        let colors = (self.cfg.scene.color, self.cfg.scene.accent);
        let mut bake = false;
        let mut saved_changed = false;
        widgets::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            let n = self.overlays.drafts.len();
            ui.horizontal(|ui| {
                widgets::section(ui, "On top");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    widgets::caption(ui, format!("{n} of {MAX_OVERLAYS}"));
                });
            });
            widgets::caption(
                ui,
                "Layers that play over any effect and stay when you switch. Mix key \
                 ripples into a rainbow, starlight into aurora, music into anything.",
            );
            let mut op = None;
            let mut pal = Palette {
                scene: colors,
                saved: &mut self.cfg.gradients,
                saved_changed: false,
            };
            for i in 0..n {
                let selected = self.overlays.selected == Some(i);
                let layer = &mut self.overlays.drafts[i];
                Frame::new()
                    .fill(desk::SURFACE)
                    .corner_radius(16)
                    .inner_margin(Margin::same(12))
                    .stroke(if selected {
                        desk::line(1.2, alpha(MINT, 0.5))
                    } else {
                        egui::Stroke::NONE
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.push_id(("overlay", i), |ui| {
                            if let Some(o) = editor::layer_header(ui, i, n, layer, selected, true) {
                                op = Some(o);
                            }
                            if selected {
                                editor::layer_body(ui, i, layer, &mut pal);
                            }
                        });
                    });
            }
            saved_changed = pal.saved_changed;
            let drafts = &mut self.overlays.drafts;
            let sel = &mut self.overlays.selected;
            match op {
                Some(LayerOp::Select(i)) => *sel = if *sel == Some(i) { None } else { Some(i) },
                Some(LayerOp::Up(i)) if i + 1 < n => {
                    drafts.swap(i, i + 1);
                    *sel = Some(i + 1);
                }
                Some(LayerOp::Down(i)) if i > 0 => {
                    drafts.swap(i, i - 1);
                    *sel = Some(i - 1);
                }
                Some(LayerOp::Remove(i)) if i < n => {
                    drafts.remove(i);
                    *sel = None;
                }
                _ => {}
            }
            if drafts.len() < MAX_OVERLAYS {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    for (label, draft) in presets() {
                        if widgets::pill_button(ui, &format!("+ {label}"))
                            .on_hover_text("Add on top")
                            .clicked()
                        {
                            drafts.push(draft);
                            *sel = Some(drafts.len() - 1);
                        }
                    }
                });
            }
            if !drafts.is_empty() {
                if effect == Effect::Off {
                    widgets::caption(ui, "Off keeps every light off, these layers too.");
                } else if base_len == 0 {
                    // A custom effect with no layers: nothing to fold into.
                } else if base_len + drafts.len() > MAX_LAYERS {
                    widgets::caption(
                        ui,
                        format!(
                            "To fold this into one effect, use at most {MAX_LAYERS} layers \
                             together ({} now).",
                            base_len + drafts.len()
                        ),
                    );
                } else if widgets::ghost(ui, "Make it one custom effect")
                    .on_hover_text(
                        "Combine the effect and these layers into one effect you can \
                         edit, save to your library and share",
                    )
                    .clicked()
                {
                    bake = true;
                }
            }
        });
        if self.overlays.drafts != before {
            let layers: Vec<Layer> = self
                .overlays
                .drafts
                .iter()
                .map(LayerDraft::to_layer)
                .collect();
            if layers.len() <= MAX_OVERLAYS && layers.iter().all(|l| l.validate().is_ok()) {
                self.cfg.scene.overlays = layers;
                self.overlays.synced = self.cfg.scene.overlays.clone();
                self.changed();
            }
        }
        if bake {
            self.bake_overlays();
        }
        if saved_changed {
            self.changed();
        }
    }

    /// Layers in the chosen effect itself (0 when Off or a custom effect is missing).
    fn base_len(&self) -> usize {
        let s = &self.cfg.scene;
        match s.effect {
            Effect::Custom => s.custom.as_ref().map_or(0, |d| d.layers.len()),
            e => builtin(e).map_or(0, |d| d.layers.len()),
        }
    }

    /// Folds the on-top layers into one custom effect and opens it in the layer editor.
    fn bake_overlays(&mut self) {
        let scene = &mut self.cfg.scene;
        let base = match scene.effect {
            Effect::Off => None,
            Effect::Custom => scene.custom.clone(),
            e => builtin(e),
        };
        let Some(mut def) = base else {
            return;
        };
        def.layers.extend(scene.overlays.iter().cloned());
        if def.validate().is_err() {
            return;
        }
        if scene.effect != Effect::Custom {
            scene.custom_name = format!("{} mix", scene.effect.label());
        }
        scene.custom = Some(def);
        scene.effect = Effect::Custom;
        scene.overlays.clear();
        self.overlays.selected = None;
        self.changed();
        self.show_editor();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chroma_core::Scene;

    #[test]
    fn every_preset_is_a_valid_layer_and_four_fill_the_stack() {
        let layers: Vec<Layer> = presets().iter().map(|(_, d)| d.to_layer()).collect();
        for (layer, (label, _)) in layers.iter().zip(presets()) {
            assert!(layer.validate().is_ok(), "{label}");
            assert_ne!(
                layer.blend,
                Blend::Normal,
                "{label} must not hide the effect"
            );
        }
        let mut def = builtin(Effect::Solid).unwrap();
        def.layers = vec![def.layers[0].clone(); MAX_LAYERS];
        let scene = Scene {
            effect: Effect::Custom,
            custom: Some(def),
            overlays: layers.into_iter().take(MAX_OVERLAYS).collect(),
            ..Scene::default()
        };
        assert!(scene.validate().is_ok());
        assert!(scene.program().needs().keys);
    }
}
