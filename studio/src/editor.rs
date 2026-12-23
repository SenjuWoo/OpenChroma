//! Layer editor (ADR-017): add, remove and reorder up to 8 layers, with controls per
//! source, blend, opacity, drive and device kinds. Edits go straight into
//! `Scene.custom`, so the desk shows the result as you work.
//!
//! The editor never produces an invalid definition: every control is limited to the
//! ranges of `EffectDef::validate`, [`Draft::to_def`] clamps again, and the result is
//! validated before it reaches the scene.

use crate::{
    app::{Studio, Tone},
    desk::{self, CONTROL, CONTROL_HI, FAINT, MINT, MUTED, RAISED, TEXT, alpha, mix},
    gradient_ui::{self, Palette},
    library, widgets,
};
use chroma_core::{
    Effect, Kind, Rgb,
    effect::{
        AudioMode, Axis, Blend, ColorBy, Drive, EffectDef, Fill, Input, Layer, MAX_LAYERS,
        MAX_STOPS, Paint, Shape, Source, Stop, Wrap, builtin,
    },
};
use eframe::egui::{self, Align2, Frame, Margin, RichText, Sense, Ui, pos2, vec2};
use std::ops::RangeInclusive;

/// The source kinds of format 1, in menu order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Solid,
    Breath,
    Wave,
    Spectrum,
    Aurora,
    Screen,
    Gradient,
    Noise,
    Sparkle,
    Ripple,
    Reactive,
    Audio,
}

impl SourceKind {
    pub const ALL: [SourceKind; 12] = [
        SourceKind::Solid,
        SourceKind::Gradient,
        SourceKind::Noise,
        SourceKind::Sparkle,
        SourceKind::Ripple,
        SourceKind::Reactive,
        SourceKind::Audio,
        SourceKind::Breath,
        SourceKind::Wave,
        SourceKind::Spectrum,
        SourceKind::Aurora,
        SourceKind::Screen,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SourceKind::Solid => "Solid colour",
            SourceKind::Breath => "Breathing",
            SourceKind::Wave => "Wave",
            SourceKind::Spectrum => "Rainbow",
            SourceKind::Aurora => "Aurora",
            SourceKind::Screen => "Screen colours",
            SourceKind::Gradient => "Gradient",
            SourceKind::Noise => "Clouds (noise)",
            SourceKind::Sparkle => "Starlight twinkles",
            SourceKind::Ripple => "Key ripples",
            SourceKind::Reactive => "Key glow (reactive)",
            SourceKind::Audio => "Music",
        }
    }

    fn of(source: &Source) -> SourceKind {
        match source {
            Source::Solid { .. } => SourceKind::Solid,
            Source::Breath { .. } => SourceKind::Breath,
            Source::Wave { .. } => SourceKind::Wave,
            Source::Spectrum { .. } => SourceKind::Spectrum,
            Source::Aurora { .. } => SourceKind::Aurora,
            Source::Screen => SourceKind::Screen,
            Source::Gradient { .. } => SourceKind::Gradient,
            Source::Noise { .. } => SourceKind::Noise,
            Source::Sparkle { .. } => SourceKind::Sparkle,
            Source::Ripple { .. } => SourceKind::Ripple,
            Source::Reactive { .. } => SourceKind::Reactive,
            Source::Audio { .. } => SourceKind::Audio,
        }
    }
}

const BLENDS: [(Blend, &str); 5] = [
    (Blend::Normal, "Normal"),
    (Blend::Add, "Add"),
    (Blend::Multiply, "Multiply"),
    (Blend::Screen, "Screen"),
    (Blend::Lighten, "Lighten"),
];
const DRIVES: [(Option<Input>, &str); 7] = [
    (None, "Nothing (steady)"),
    (Some(Input::Level), "Music level"),
    (Some(Input::Bass), "Bass"),
    (Some(Input::Mid), "Mids"),
    (Some(Input::Treble), "Treble"),
    (Some(Input::Beat), "Beat"),
    (Some(Input::Keys), "Typing"),
];
const SHAPES: [(Shape, &str); 3] = [
    (Shape::Linear, "Straight"),
    (Shape::Radial, "Circle"),
    (Shape::Angular, "Sweep"),
];
const WRAPS: [(Wrap, &str); 3] = [
    (Wrap::Repeat, "Repeat"),
    (Wrap::Mirror, "Mirror"),
    (Wrap::Clamp, "Stretch ends"),
];
const MODES: [(AudioMode, &str); 3] = [
    (AudioMode::Level, "Pulse with level"),
    (AudioMode::Bars, "Bars"),
    (AudioMode::Spectrum, "Spectrum"),
];
const AXES: [(Axis, &str); 3] = [
    (Axis::X, "Left to right"),
    (Axis::Y, "Bottom to top"),
    (Axis::Radius, "From the centre"),
];
const KINDS: [(Kind, &str); 10] = [
    (Kind::Keyboard, "Keyboard"),
    (Kind::Mouse, "Mouse"),
    (Kind::Speaker, "Speakers"),
    (Kind::Headset, "Headset"),
    (Kind::Monitor, "Monitor"),
    (Kind::Motherboard, "Motherboard"),
    (Kind::Gpu, "Graphics card"),
    (Kind::Memory, "Memory"),
    (Kind::Strip, "Strips and fans"),
    (Kind::Generic, "Other"),
];

// Exact ranges from `EffectDef::validate`.
const OPACITY: RangeInclusive<f32> = 0.0..=1.0;
const BREATH_PERIOD: RangeInclusive<f32> = 0.5..=30.0;
const WAVE_SCALE: RangeInclusive<f32> = 0.1..=10.0;
const WAVE_PERIOD: RangeInclusive<f32> = 0.5..=60.0;
const SPECTRUM_PERIOD: RangeInclusive<f32> = 0.5..=120.0;
const ANGLE: RangeInclusive<f32> = -360.0..=360.0;
const SCROLL: RangeInclusive<f32> = -4.0..=4.0;
const NOISE_SCALE: RangeInclusive<f32> = 0.1..=20.0;
const NOISE_SPEED: RangeInclusive<f32> = 0.0..=4.0;
const DENSITY: RangeInclusive<f32> = 0.0..=1.0;
const RATE: RangeInclusive<f32> = 0.05..=10.0;
const WIDTH: RangeInclusive<f32> = 0.005..=0.3;
const RING_SPEED: RangeInclusive<f32> = 0.05..=3.0;
const LIFE: RangeInclusive<f32> = 0.1..=5.0;
const RAIN: RangeInclusive<f32> = 0.0..=10.0;
const SENSITIVITY: RangeInclusive<f32> = 0.1..=4.0;
const RADIUS: RangeInclusive<f32> = 0.01..=0.5;

/// Clamps into a range; NaN and infinities become the low end.
fn fit(v: f32, r: &RangeInclusive<f32>) -> f32 {
    if v.is_finite() {
        v.clamp(*r.start(), *r.end())
    } else {
        *r.start()
    }
}

/// One layer while editing. It keeps the parameters of every source kind, so switching
/// the kind back and forth does not lose values.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerDraft {
    pub kind: SourceKind,
    pub color: Paint,
    pub accent: Paint,
    pub background: Paint,
    pub period: f32,
    pub scale: f32,
    pub angle: f32,
    pub scroll: f32,
    pub shape: Shape,
    pub wrap: Wrap,
    pub stops: Vec<Stop>,
    pub noise_speed: f32,
    pub density: f32,
    pub rate: f32,
    pub width: f32,
    pub ring_speed: f32,
    pub life: f32,
    pub rain: f32,
    /// Key glow radius (reactive).
    pub radius: f32,
    /// A new colour for every key press (ripple, reactive).
    pub rainbow: bool,
    /// Colours from `stops` instead of one colour (key glow, ripple, stars, breathing,
    /// music); wins over `rainbow`.
    pub gradient_on: bool,
    pub color_by: ColorBy,
    pub mode: AudioMode,
    pub axis: Axis,
    pub sensitivity: f32,
    pub blend: Blend,
    pub opacity: f32,
    pub drive: Option<Input>,
    pub drive_amount: f32,
    pub kinds: Vec<Kind>,
}

impl Default for LayerDraft {
    fn default() -> Self {
        LayerDraft {
            kind: SourceKind::Solid,
            color: Paint::Primary,
            accent: Paint::Accent,
            background: Paint::Rgb([0, 0, 0]),
            period: 6.0,
            scale: 1.0,
            angle: 0.0,
            scroll: 0.0,
            shape: Shape::Linear,
            wrap: Wrap::Repeat,
            stops: vec![
                Stop {
                    at: 0.0,
                    color: Paint::Primary,
                },
                Stop {
                    at: 1.0,
                    color: Paint::Accent,
                },
            ],
            noise_speed: 1.0,
            density: 0.35,
            rate: 0.6,
            width: 0.035,
            ring_speed: 0.55,
            life: 1.4,
            rain: 0.6,
            radius: 0.05,
            rainbow: false,
            gradient_on: false,
            color_by: ColorBy::Progress,
            mode: AudioMode::Spectrum,
            axis: Axis::X,
            sensitivity: 1.0,
            blend: Blend::Normal,
            opacity: 1.0,
            drive: None,
            drive_amount: 1.0,
            kinds: Vec::new(),
        }
    }
}

impl LayerDraft {
    pub fn from_layer(layer: &Layer) -> LayerDraft {
        let mut d = LayerDraft {
            kind: SourceKind::of(&layer.source),
            blend: layer.blend,
            opacity: layer.opacity,
            drive: layer.drive.map(|d| d.input),
            drive_amount: layer.drive.map_or(1.0, |d| d.amount),
            kinds: layer.kinds.clone(),
            ..LayerDraft::default()
        };
        if let Some(fill) = layer.source.fill() {
            d.gradient_on = true;
            d.stops = fill.stops.clone();
            d.color_by = fill.by;
        }
        match layer.source.clone() {
            Source::Solid { color } => d.color = color,
            Source::Breath { color, period, .. } => (d.color, d.period) = (color, period),
            Source::Wave {
                a,
                b,
                scale,
                period,
            } => (d.color, d.accent, d.scale, d.period) = (a, b, scale, period),
            Source::Spectrum { scale, period } => (d.scale, d.period) = (scale, period),
            Source::Aurora { a, b } => (d.color, d.accent) = (a, b),
            Source::Screen => {}
            Source::Gradient {
                stops,
                shape,
                angle,
                scale,
                scroll,
                wrap,
            } => {
                (d.stops, d.shape, d.angle, d.scale, d.scroll, d.wrap) =
                    (stops, shape, angle, scale, scroll, wrap)
            }
            Source::Noise {
                stops,
                scale,
                speed,
            } => (d.stops, d.scale, d.noise_speed) = (stops, scale, speed),
            Source::Sparkle {
                color,
                background,
                density,
                rate,
                ..
            } => (d.color, d.background, d.density, d.rate) = (color, background, density, rate),
            Source::Ripple {
                color,
                background,
                width,
                speed,
                life,
                rain,
                rainbow,
                ..
            } => {
                (d.color, d.background, d.width, d.ring_speed, d.life, d.rain) =
                    (color, background, width, speed, life, rain);
                d.rainbow = rainbow;
            }
            Source::Reactive {
                color,
                background,
                radius,
                life,
                rainbow,
                ..
            } => {
                (d.color, d.background, d.radius, d.life, d.rainbow) =
                    (color, background, radius, life, rainbow)
            }
            Source::Audio {
                mode,
                axis,
                color,
                accent,
                background,
                sensitivity,
                ..
            } => {
                (
                    d.mode,
                    d.axis,
                    d.color,
                    d.accent,
                    d.background,
                    d.sensitivity,
                ) = (mode, axis, color, accent, background, sensitivity)
            }
        }
        d
    }

    fn clean_stops(&self) -> Vec<Stop> {
        let mut stops: Vec<Stop> = self
            .stops
            .iter()
            .take(MAX_STOPS)
            .map(|s| Stop {
                at: fit(s.at, &(0.0..=1.0)),
                color: s.color,
            })
            .collect();
        let fallback = LayerDraft::default().stops;
        while stops.len() < 2 {
            stops.push(fallback[stops.len()]);
        }
        stops
    }

    /// Whether this kind of layer can take its colours from a gradient.
    pub fn takes_gradient(&self) -> bool {
        matches!(
            self.kind,
            SourceKind::Breath
                | SourceKind::Sparkle
                | SourceKind::Ripple
                | SourceKind::Reactive
                | SourceKind::Audio
        )
    }

    fn fill(&self) -> Option<Fill> {
        self.gradient_on.then(|| Fill {
            stops: self.clean_stops(),
            by: self.color_by,
        })
    }

    /// The layer, every number inside its valid range.
    pub fn to_layer(&self) -> Layer {
        let rainbow = self.rainbow;
        let source = match self.kind {
            SourceKind::Solid => Source::Solid { color: self.color },
            SourceKind::Breath => Source::Breath {
                color: self.color,
                period: fit(self.period, &BREATH_PERIOD),
                gradient: self.fill(),
            },
            SourceKind::Wave => Source::Wave {
                a: self.color,
                b: self.accent,
                scale: fit(self.scale, &WAVE_SCALE),
                period: fit(self.period, &WAVE_PERIOD),
            },
            SourceKind::Spectrum => Source::Spectrum {
                scale: fit(self.scale, &WAVE_SCALE),
                period: fit(self.period, &SPECTRUM_PERIOD),
            },
            SourceKind::Aurora => Source::Aurora {
                a: self.color,
                b: self.accent,
            },
            SourceKind::Screen => Source::Screen,
            SourceKind::Gradient => Source::Gradient {
                stops: self.clean_stops(),
                shape: self.shape,
                angle: fit(self.angle, &ANGLE),
                scale: fit(self.scale, &WAVE_SCALE),
                scroll: fit(self.scroll, &SCROLL),
                wrap: self.wrap,
            },
            SourceKind::Noise => Source::Noise {
                stops: self.clean_stops(),
                scale: fit(self.scale, &NOISE_SCALE),
                speed: fit(self.noise_speed, &NOISE_SPEED),
            },
            SourceKind::Sparkle => Source::Sparkle {
                color: self.color,
                background: self.background,
                density: fit(self.density, &DENSITY),
                rate: fit(self.rate, &RATE),
                gradient: self.fill(),
            },
            SourceKind::Ripple => Source::Ripple {
                color: self.color,
                background: self.background,
                width: fit(self.width, &WIDTH),
                speed: fit(self.ring_speed, &RING_SPEED),
                life: fit(self.life, &LIFE),
                rain: fit(self.rain, &RAIN),
                rainbow,
                gradient: self.fill(),
            },
            SourceKind::Reactive => Source::Reactive {
                color: self.color,
                background: self.background,
                radius: fit(self.radius, &RADIUS),
                life: fit(self.life, &LIFE),
                rainbow,
                gradient: self.fill(),
            },
            SourceKind::Audio => Source::Audio {
                mode: self.mode,
                axis: self.axis,
                color: self.color,
                accent: self.accent,
                background: self.background,
                sensitivity: fit(self.sensitivity, &SENSITIVITY),
                gradient: self.fill(),
            },
        };
        let mut kinds: Vec<Kind> = Vec::new();
        for k in &self.kinds {
            if !kinds.contains(k) {
                kinds.push(*k);
            }
        }
        Layer {
            source,
            blend: self.blend,
            opacity: fit(self.opacity, &OPACITY),
            drive: self.drive.map(|input| Drive {
                input,
                amount: fit(self.drive_amount, &OPACITY),
            }),
            kinds,
        }
    }
}

/// The whole stack while editing, bottom layer first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    pub layers: Vec<LayerDraft>,
}

impl Draft {
    pub fn from_def(def: &EffectDef) -> Draft {
        Draft {
            layers: def.layers.iter().map(LayerDraft::from_layer).collect(),
        }
    }

    /// Always a valid definition: 1 to 8 layers, every number in range.
    pub fn to_def(&self) -> EffectDef {
        let mut layers: Vec<Layer> = self
            .layers
            .iter()
            .take(MAX_LAYERS)
            .map(LayerDraft::to_layer)
            .collect();
        if layers.is_empty() {
            layers.push(LayerDraft::default().to_layer());
        }
        EffectDef { layers }
    }
}

/// What the editor keeps between frames.
#[derive(Default)]
pub struct EditorState {
    pub open: bool,
    pub draft: Draft,
    /// The scene definition the draft was last built from or written to.
    synced: Option<EffectDef>,
    /// Expanded layer.
    pub selected: usize,
    /// "Save to library" form: name and author.
    pub saving: Option<(String, String)>,
    pub save_error: Option<String>,
    author: String,
}

impl Studio {
    /// Makes the current effect editable: a built-in is copied into `scene.custom`
    /// and the scene switches to Custom. Returns whether the scene changed.
    pub fn customise(&mut self) -> bool {
        let scene = &mut self.cfg.scene;
        if scene.effect == Effect::Custom && scene.custom.is_some() {
            return false;
        }
        let from = scene.effect;
        let def = builtin(from)
            .or_else(|| builtin(Effect::Solid))
            .unwrap_or(EffectDef { layers: Vec::new() });
        scene.custom = Some(def);
        scene.effect = Effect::Custom;
        scene.custom_name = if from == Effect::Custom {
            "Custom".into()
        } else {
            format!("{} (custom)", from.label())
        };
        true
    }

    /// Opens the layer editor on the current effect.
    pub fn open_editor(&mut self) {
        if self.customise() {
            self.changed();
        }
        self.show_editor();
    }

    /// Shows the editor with the top layer expanded (no scene change).
    pub fn show_editor(&mut self) {
        self.editor.open = true;
        self.editor.selected = self
            .cfg
            .scene
            .custom
            .as_ref()
            .map_or(0, |d| d.layers.len().saturating_sub(1));
    }

    /// The layer editor panel (shown in place of the effect card).
    pub fn editor(&mut self, ui: &mut Ui) {
        if self.cfg.scene.custom != self.editor.synced {
            let def = self
                .cfg
                .scene
                .custom
                .clone()
                .or_else(|| builtin(Effect::Solid))
                .unwrap_or(EffectDef { layers: Vec::new() });
            self.editor.draft = Draft::from_def(&def);
            self.editor.synced = self.cfg.scene.custom.clone();
        }
        let before = self.editor.draft.clone();
        let mut close = false;
        let mut scene_changed = false;
        widgets::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.horizontal(|ui| {
                widgets::section(ui, "Layer editor");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::primary(ui, "Done").clicked() {
                        close = true;
                    }
                });
            });
            widgets::caption(
                ui,
                "Layers draw from the bottom (1) up. Your desk shows every change at once.",
            );
            let mut name = self.cfg.scene.custom_name.clone();
            widgets::row(ui, "Name", |ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut name)
                        .char_limit(library::MAX_NAME)
                        .desired_width(200.0),
                );
                if resp.changed() {
                    self.cfg.scene.custom_name = library::clean_line(&name);
                    scene_changed = true;
                }
            });
            let mut color = self.cfg.scene.color;
            if crate::inspector::colour_row(ui, "Primary colour", &mut color) {
                self.cfg.scene.color = color;
                scene_changed = true;
            }
            let mut accent = self.cfg.scene.accent;
            if crate::inspector::colour_row(ui, "Accent colour", &mut accent) {
                self.cfg.scene.accent = accent;
                scene_changed = true;
            }
        });
        let mut pal = Palette {
            scene: (self.cfg.scene.color, self.cfg.scene.accent),
            saved: &mut self.cfg.gradients,
            saved_changed: false,
        };
        let n = self.editor.draft.layers.len();
        let mut op: Option<LayerOp> = None;
        for i in 0..n {
            let selected = self.editor.selected == i;
            let layer = &mut self.editor.draft.layers[i];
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
                    ui.push_id(("layer", i), |ui| {
                        if let Some(o) = layer_header(ui, i, n, layer, selected, n > 1) {
                            op = Some(o);
                        }
                        if selected {
                            layer_body(ui, i, layer, &mut pal);
                        }
                    });
                });
        }
        scene_changed |= pal.saved_changed;
        match op {
            Some(LayerOp::Select(i)) => self.editor.selected = i,
            Some(LayerOp::Up(i)) if i + 1 < n => {
                self.editor.draft.layers.swap(i, i + 1);
                self.editor.selected = i + 1;
            }
            Some(LayerOp::Down(i)) if i > 0 => {
                self.editor.draft.layers.swap(i, i - 1);
                self.editor.selected = i - 1;
            }
            Some(LayerOp::Remove(i)) if n > 1 => {
                self.editor.draft.layers.remove(i);
                self.editor.selected = self.editor.selected.min(n - 2);
            }
            _ => {}
        }
        ui.horizontal(|ui| {
            let can_add = self.editor.draft.layers.len() < MAX_LAYERS;
            if ui
                .add_enabled_ui(can_add, |ui| widgets::soft(ui, "Add layer"))
                .inner
                .on_hover_text("Adds a layer on top")
                .clicked()
            {
                self.editor.draft.layers.push(LayerDraft {
                    kind: SourceKind::Sparkle,
                    blend: Blend::Lighten,
                    ..LayerDraft::default()
                });
                self.editor.selected = self.editor.draft.layers.len() - 1;
            }
            widgets::caption(
                ui,
                format!("{} of {MAX_LAYERS} layers", self.editor.draft.layers.len()),
            );
        });
        self.save_form(ui);
        if self.editor.draft != before {
            let def = self.editor.draft.to_def();
            if def.validate().is_ok() {
                self.cfg.scene.custom = Some(def);
                self.cfg.scene.effect = Effect::Custom;
                self.editor.synced = self.cfg.scene.custom.clone();
                scene_changed = true;
            }
        }
        if scene_changed {
            self.changed();
        }
        if close {
            self.editor.open = false;
            self.editor.saving = None;
        }
    }

    fn save_form(&mut self, ui: &mut Ui) {
        widgets::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            let mut submit = false;
            let mut cancel = false;
            match self.editor.saving.as_mut() {
                None => {
                    if widgets::primary(ui, "Save to library").clicked() {
                        let name = self.cfg.scene.custom_name.clone();
                        self.editor.saving = Some((name, self.editor.author.clone()));
                        self.editor.save_error = None;
                    }
                    widgets::caption(ui, "Keep this effect in My library to reuse or share it.");
                }
                Some((name, author)) => {
                    widgets::caption(ui, "Name");
                    ui.add(
                        egui::TextEdit::singleline(name)
                            .char_limit(library::MAX_NAME)
                            .desired_width(f32::INFINITY),
                    );
                    widgets::caption(ui, "Your name (optional, shown when you share it)");
                    ui.add(
                        egui::TextEdit::singleline(author)
                            .char_limit(library::MAX_NAME)
                            .desired_width(f32::INFINITY),
                    );
                    if let Some(e) = &self.editor.save_error {
                        ui.label(
                            RichText::new(e)
                                .font(desk::regular(12.5))
                                .color(desk::CORAL),
                        );
                    }
                    ui.horizontal(|ui| {
                        if widgets::primary(ui, "Save").clicked() {
                            submit = true;
                        }
                        if widgets::ghost(ui, "Cancel").clicked() {
                            cancel = true;
                        }
                    });
                    widgets::caption(ui, "Saving under an existing name updates that effect.");
                }
            }
            if cancel {
                self.editor.saving = None;
            }
            if submit && let Some((name, author)) = self.editor.saving.clone() {
                let def = self.editor.draft.to_def();
                let s = &self.cfg.scene;
                let defaults = library::Defaults {
                    color: s.color,
                    accent: s.accent,
                    speed: s.speed.clamp(0.1, 4.0),
                };
                match library::save(&self.library.store, &name, &author, &def, defaults) {
                    Ok(f) => {
                        self.editor.author = library::clean_line(&author);
                        self.editor.saving = None;
                        self.editor.save_error = None;
                        self.library.reload();
                        if self.cfg.scene.custom_name != f.name {
                            self.cfg.scene.custom_name = f.name.clone();
                            self.changed();
                        }
                        self.toast(format!("Saved \"{}\" to My library", f.name), Tone::Good);
                    }
                    Err(e) => self.editor.save_error = Some(e),
                }
            }
        });
    }
}

pub(crate) enum LayerOp {
    Select(usize),
    Up(usize),
    Down(usize),
    Remove(usize),
}

/// One layer's title row: select, move up and down, remove (when `removable`).
pub(crate) fn layer_header(
    ui: &mut Ui,
    i: usize,
    n: usize,
    layer: &LayerDraft,
    selected: bool,
    removable: bool,
) -> Option<LayerOp> {
    let mut op = None;
    ui.horizontal(|ui| {
        // Three 28 px buttons, 2 px apart, after the default gap.
        let spacing = ui.spacing().item_spacing.x;
        let width = (ui.available_width() - 3.0 * 28.0 - 2.0 * 2.0 - spacing).max(80.0);
        let (rect, resp) = ui.allocate_exact_size(vec2(width, 34.0), Sense::click());
        let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
        let p = ui.painter();
        p.rect_filled(rect, 8, alpha(CONTROL, hot * 0.6));
        p.text(
            pos2(rect.left() + 6.0, rect.center().y),
            Align2::LEFT_CENTER,
            format!("{}", i + 1),
            desk::strong(13.0),
            if selected { MINT } else { FAINT },
        );
        let title = widgets::one_line(
            p,
            layer.kind.label().to_string(),
            if selected {
                desk::strong(13.5)
            } else {
                desk::regular(13.5)
            },
            TEXT,
            rect.width() - 30.0,
        );
        p.galley(pos2(rect.left() + 24.0, rect.top() + 1.0), title, TEXT);
        let blend = BLENDS
            .iter()
            .find(|(b, _)| *b == layer.blend)
            .map_or("", |(_, l)| *l);
        p.text(
            pos2(rect.left() + 24.0, rect.bottom() - 1.0),
            Align2::LEFT_BOTTOM,
            format!("{blend}  ·  {:.0}%", layer.opacity * 100.0),
            desk::regular(11.0),
            FAINT,
        );
        if resp.clicked() {
            op = Some(LayerOp::Select(i));
        }
        ui.spacing_mut().item_spacing.x = 2.0;
        let up = ui
            .add_enabled_ui(i + 1 < n, |ui| {
                widgets::icon_button(ui, 28.0, false, |p, c, col| chevron(p, c, col, true))
            })
            .inner
            .on_hover_text("Move up (draw later)");
        if up.clicked() {
            op = Some(LayerOp::Up(i));
        }
        let down = ui
            .add_enabled_ui(i > 0, |ui| {
                widgets::icon_button(ui, 28.0, false, |p, c, col| chevron(p, c, col, false))
            })
            .inner
            .on_hover_text("Move down (draw earlier)");
        if down.clicked() {
            op = Some(LayerOp::Down(i));
        }
        let remove = ui
            .add_enabled_ui(removable, |ui| {
                widgets::icon_button(ui, 28.0, false, |p, c, col| {
                    desk::icon::close(p, c, 18.0, col)
                })
            })
            .inner
            .on_hover_text("Remove layer");
        if remove.clicked() {
            op = Some(LayerOp::Remove(i));
        }
    });
    op
}

fn chevron(p: &egui::Painter, c: egui::Pos2, color: egui::Color32, up: bool) {
    let d = 4.5;
    let s = if up { -1.0 } else { 1.0 };
    p.add(egui::epaint::PathShape::line(
        vec![
            c + vec2(-d, -d * 0.5 * s),
            c + vec2(0.0, d * 0.5 * s),
            c + vec2(d, -d * 0.5 * s),
        ],
        desk::line(1.6, color),
    ));
}

/// Select from a table of (value, label).
pub(crate) fn pick<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    table: &[(T, &str)],
    value: &mut T,
) -> bool {
    let labels: Vec<String> = table.iter().map(|(_, l)| l.to_string()).collect();
    let mut idx = table.iter().position(|(v, _)| v == value).unwrap_or(0);
    if widgets::select(ui, id, &labels, &mut idx) {
        *value = table[idx].0;
        true
    } else {
        false
    }
}

pub(crate) fn labelled(ui: &mut Ui, label: &str) {
    ui.label(RichText::new(label).font(desk::regular(13.5)).color(TEXT));
}

/// A slider limited to `range`.
fn num(
    ui: &mut Ui,
    label: &str,
    v: &mut f32,
    range: RangeInclusive<f32>,
    fmt: impl Fn(f32) -> String,
) {
    let mut x = fit(*v, &range);
    if widgets::slider(ui, label, &mut x, range.clone(), fmt) {
        *v = fit(x, &range);
    }
}

fn pct(v: f32) -> String {
    format!("{:.0}%", v * 100.0)
}

pub(crate) fn layer_body(ui: &mut Ui, i: usize, d: &mut LayerDraft, pal: &mut Palette) {
    let scene = pal.scene;
    labelled(ui, "Draws");
    let kinds: Vec<(SourceKind, &str)> = SourceKind::ALL.iter().map(|k| (*k, k.label())).collect();
    pick(ui, &format!("src-{i}"), &kinds, &mut d.kind);
    match d.kind {
        SourceKind::Solid => {
            paint_row(ui, "Colour", &mut d.color, scene);
        }
        SourceKind::Breath => {
            colours(ui, d, pal);
            num(
                ui,
                "Seconds per breath",
                &mut d.period,
                BREATH_PERIOD,
                |v| format!("{v:.1} s"),
            );
        }
        SourceKind::Wave => {
            paint_row(ui, "Colour A", &mut d.color, scene);
            paint_row(ui, "Colour B", &mut d.accent, scene);
            num(ui, "Wave size", &mut d.scale, WAVE_SCALE, |v| {
                format!("{v:.1}x")
            });
            num(ui, "Seconds per wave", &mut d.period, WAVE_PERIOD, |v| {
                format!("{v:.1} s")
            });
        }
        SourceKind::Spectrum => {
            num(ui, "Rainbow size", &mut d.scale, WAVE_SCALE, |v| {
                format!("{v:.1}x")
            });
            num(
                ui,
                "Seconds per cycle",
                &mut d.period,
                SPECTRUM_PERIOD,
                |v| format!("{v:.0} s"),
            );
        }
        SourceKind::Aurora => {
            paint_row(ui, "Colour A", &mut d.color, scene);
            paint_row(ui, "Colour B", &mut d.accent, scene);
        }
        SourceKind::Screen => {
            widgets::caption(
                ui,
                "Each light follows the part of the screen it sits under.",
            );
        }
        SourceKind::Gradient => {
            labelled(ui, "Shape");
            pick(ui, &format!("shape-{i}"), &SHAPES, &mut d.shape);
            if d.shape == Shape::Linear {
                num(ui, "Direction", &mut d.angle, ANGLE, |v| format!("{v:.0}°"));
            }
            num(ui, "Size", &mut d.scale, WAVE_SCALE, |v| format!("{v:.1}x"));
            num(ui, "Movement", &mut d.scroll, SCROLL, |v| {
                if v.abs() < 0.005 {
                    "still".into()
                } else {
                    format!("{v:+.2}/s")
                }
            });
            labelled(ui, "At the ends");
            pick(ui, &format!("wrap-{i}"), &WRAPS, &mut d.wrap);
            labelled(ui, "Colours");
            gradient_ui::editor(ui, &mut d.stops, pal);
        }
        SourceKind::Noise => {
            num(ui, "Cloud size", &mut d.scale, NOISE_SCALE, |v| {
                format!("{v:.1}")
            });
            num(ui, "Drift speed", &mut d.noise_speed, NOISE_SPEED, |v| {
                format!("{v:.2}x")
            });
            labelled(ui, "Colours");
            gradient_ui::editor(ui, &mut d.stops, pal);
        }
        SourceKind::Sparkle => {
            colours(ui, d, pal);
            paint_row(ui, "Between", &mut d.background, scene);
            num(ui, "Density", &mut d.density, DENSITY, pct);
            num(ui, "Twinkle rate", &mut d.rate, RATE, |v| {
                format!("{v:.2}/s")
            });
        }
        SourceKind::Ripple => {
            colours(ui, d, pal);
            paint_row(ui, "Between", &mut d.background, scene);
            num(ui, "Ring speed", &mut d.ring_speed, RING_SPEED, |v| {
                format!("{v:.2}")
            });
            num(ui, "Ring width", &mut d.width, WIDTH, |v| format!("{v:.3}"));
            num(ui, "Ring life", &mut d.life, LIFE, |v| format!("{v:.1} s"));
            num(ui, "Rain while idle", &mut d.rain, RAIN, |v| {
                if v < 0.005 {
                    "none (keys only)".into()
                } else {
                    format!("{v:.1}/s")
                }
            });
        }
        SourceKind::Reactive => {
            colours(ui, d, pal);
            paint_row(ui, "Between", &mut d.background, scene);
            num(ui, "Glow size", &mut d.radius, RADIUS, |v| {
                format!("{v:.2}")
            });
            num(ui, "Fade time", &mut d.life, LIFE, |v| format!("{v:.1} s"));
        }
        SourceKind::Audio => {
            labelled(ui, "Style");
            pick(ui, &format!("mode-{i}"), &MODES, &mut d.mode);
            if d.mode != AudioMode::Level {
                labelled(ui, "Direction");
                pick(ui, &format!("axis-{i}"), &AXES, &mut d.axis);
            }
            colours(ui, d, pal);
            paint_row(ui, "Quiet", &mut d.background, scene);
            num(ui, "Sensitivity", &mut d.sensitivity, SENSITIVITY, |v| {
                format!("{v:.1}x")
            });
        }
    }
    ui.add_space(2.0);
    labelled(ui, "Blend");
    pick(ui, &format!("blend-{i}"), &BLENDS, &mut d.blend);
    num(ui, "Opacity", &mut d.opacity, OPACITY, pct);
    labelled(ui, "Follows");
    pick(ui, &format!("drive-{i}"), &DRIVES, &mut d.drive);
    if d.drive.is_some() {
        num(ui, "How much", &mut d.drive_amount, OPACITY, pct);
    }
    labelled(ui, "Devices");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for (k, label) in KINDS {
            let mut on = d.kinds.contains(&k);
            if chip_toggle(ui, label, &mut on) {
                if on {
                    d.kinds.push(k);
                } else {
                    d.kinds.retain(|x| *x != k);
                }
            }
        }
    });
    widgets::caption(
        ui,
        if d.kinds.is_empty() {
            "None picked: this layer draws on every device."
        } else {
            "This layer draws only on the picked kinds of device."
        },
    );
}

/// Where on the gradient each light takes its colour, worded for the layer's kind.
fn color_by_options(d: &LayerDraft) -> [(ColorBy, &'static str); 4] {
    let (progress, random, distance, position) = match d.kind {
        SourceKind::Reactive => (
            "Changes as it fades",
            "Random each press",
            "Centre to edge",
            "Across the desk",
        ),
        SourceKind::Ripple => (
            "Changes as it spreads",
            "Random each ring",
            "Across the ring",
            "Across the desk",
        ),
        SourceKind::Sparkle => (
            "Changes as it twinkles",
            "Random each star",
            "From the middle",
            "Across the desk",
        ),
        SourceKind::Breath => (
            "Next colour each breath",
            "Random each breath",
            "From the middle",
            "Across the desk",
        ),
        _ => (
            "By loudness",
            "Random per light",
            "From the middle",
            if d.mode == AudioMode::Level {
                "Across the desk"
            } else {
                "Along the bars"
            },
        ),
    };
    [
        (ColorBy::Progress, progress),
        (ColorBy::Random, random),
        (ColorBy::Position, position),
        (ColorBy::Distance, distance),
    ]
}

/// A layer's colours: its colour picker(s), a new colour every press (key glow and
/// ripples), or a gradient with a choice of how lights pick from it.
pub(crate) fn colours(ui: &mut Ui, d: &mut LayerDraft, pal: &mut Palette) {
    #[derive(Clone, Copy, PartialEq)]
    enum Mode {
        Picker,
        Rainbow,
        Gradient,
    }
    let rainbow_ok = matches!(d.kind, SourceKind::Ripple | SourceKind::Reactive);
    let two = d.kind == SourceKind::Audio && d.mode == AudioMode::Spectrum;
    let mut mode = if d.gradient_on {
        Mode::Gradient
    } else if d.rainbow && rainbow_ok {
        Mode::Rainbow
    } else {
        Mode::Picker
    };
    ui.horizontal(|ui| {
        labelled(ui, "Colours");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if segment(ui, "Gradient", mode == Mode::Gradient, None) {
                mode = Mode::Gradient;
            }
            if rainbow_ok && segment(ui, "Rainbow", mode == Mode::Rainbow, None) {
                mode = Mode::Rainbow;
            }
            let label = if two { "Low to high" } else { "Single" };
            if segment(ui, label, mode == Mode::Picker, None) {
                mode = Mode::Picker;
            }
        });
    });
    d.gradient_on = mode == Mode::Gradient;
    // A gradient wins over rainbow without clearing it, so a file that sets both reads
    // back unchanged.
    if rainbow_ok && mode != Mode::Gradient {
        d.rainbow = mode == Mode::Rainbow;
    }
    match mode {
        Mode::Picker => {
            let label = match d.kind {
                SourceKind::Reactive => "Glow",
                SourceKind::Ripple => "Rings",
                SourceKind::Sparkle => "Stars",
                _ if two => "Lows",
                _ => "Colour",
            };
            paint_row(ui, label, &mut d.color, pal.scene);
            if two {
                paint_row(ui, "Highs", &mut d.accent, pal.scene);
            }
        }
        Mode::Rainbow => {
            widgets::caption(
                ui,
                if d.kind == SourceKind::Ripple {
                    "Every ring gets its own colour."
                } else {
                    "Every press gets its own colour."
                },
            );
        }
        Mode::Gradient => {
            gradient_ui::editor(ui, &mut d.stops, pal);
            labelled(ui, "Colour by");
            let options = color_by_options(d);
            pick(
                ui,
                &format!("by-{:?}", ui.scope_id()),
                &options,
                &mut d.color_by,
            );
        }
    }
}

/// Primary / Accent / Fixed choice, with a colour well for Fixed.
pub(crate) fn paint_row(
    ui: &mut Ui,
    label: &str,
    paint: &mut Paint,
    (primary, accent): (Rgb, Rgb),
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).font(desk::regular(13.0)).color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if let Paint::Rgb(mut c) = *paint
                && widgets::color_well(ui, &mut c)
            {
                *paint = Paint::Rgb(c);
            }
            let current = match *paint {
                Paint::Primary => primary,
                Paint::Accent => accent,
                Paint::Rgb(c) => c,
            };
            let fixed = matches!(paint, Paint::Rgb(_));
            if segment(ui, "Fixed", fixed, None) && !fixed {
                *paint = Paint::Rgb(current);
            }
            if segment(ui, "Accent", *paint == Paint::Accent, Some(accent)) {
                *paint = Paint::Accent;
            }
            if segment(ui, "Primary", *paint == Paint::Primary, Some(primary)) {
                *paint = Paint::Primary;
            }
        });
    });
}

/// Small pill button with an optional colour dot.
fn segment(ui: &mut Ui, label: &str, on: bool, dot: Option<Rgb>) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), desk::regular(12.0), TEXT);
    let pad = if dot.is_some() { 22.0 } else { 14.0 };
    let size = vec2(galley.size().x + pad + 8.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
    let p = ui.painter();
    let fill = if on {
        desk::MINT_DEEP
    } else {
        mix(CONTROL, CONTROL_HI, hot)
    };
    p.rect_filled(rect, 13, fill);
    if let Some(c) = dot {
        p.circle_filled(pos2(rect.left() + 12.0, rect.center().y), 4.5, desk::rgb(c));
    }
    p.galley(
        pos2(
            rect.left() + if dot.is_some() { 20.0 } else { 11.0 },
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        if on { MINT } else { MUTED },
    );
    resp.clicked()
}

fn chip_toggle(ui: &mut Ui, label: &str, on: &mut bool) -> bool {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), desk::regular(12.0), TEXT);
    let size = vec2(galley.size().x + 20.0, 26.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hot = ui.ctx().animate_bool_responsive(resp.id, resp.hovered());
    let p = ui.painter();
    p.rect_filled(
        rect,
        13,
        if *on {
            desk::MINT_DEEP
        } else {
            mix(RAISED, CONTROL, 0.5 + hot * 0.5)
        },
    );
    p.galley(
        pos2(rect.left() + 10.0, rect.center().y - galley.size().y / 2.0),
        galley,
        if *on { MINT } else { MUTED },
    );
    if resp.clicked() {
        *on = !*on;
        true
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small deterministic generator for the round-trip test.
    struct Gen(u32);

    impl Gen {
        fn next(&mut self) -> u32 {
            self.0 = chroma_core::effect::hash(self.0.wrapping_add(0x9E37_79B9));
            self.0
        }
        fn f(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (hi - lo) * (self.next() as f32 / u32::MAX as f32)
        }
        fn wild(&mut self) -> f32 {
            match self.next() % 6 {
                0 => f32::NAN,
                1 => f32::INFINITY,
                2 => -1e9,
                3 => 1e9,
                _ => self.f(-50.0, 150.0),
            }
        }
        fn pick<T: Copy>(&mut self, items: &[T]) -> T {
            items[self.next() as usize % items.len()]
        }
        fn paint(&mut self) -> Paint {
            match self.next() % 3 {
                0 => Paint::Primary,
                1 => Paint::Accent,
                _ => Paint::Rgb([self.next() as u8, self.next() as u8, self.next() as u8]),
            }
        }
    }

    fn random_draft(g: &mut Gen) -> Draft {
        let n = g.next() as usize % 11; // 0 to 10 layers: also too few and too many
        let layers = (0..n)
            .map(|_| LayerDraft {
                kind: g.pick(&SourceKind::ALL),
                color: g.paint(),
                accent: g.paint(),
                background: g.paint(),
                period: g.wild(),
                scale: g.wild(),
                angle: g.wild(),
                scroll: g.wild(),
                shape: g.pick(&[Shape::Linear, Shape::Radial, Shape::Angular]),
                wrap: g.pick(&[Wrap::Repeat, Wrap::Mirror, Wrap::Clamp]),
                stops: (0..g.next() % 20)
                    .map(|_| Stop {
                        at: g.wild(),
                        color: g.paint(),
                    })
                    .collect(),
                noise_speed: g.wild(),
                density: g.wild(),
                rate: g.wild(),
                width: g.wild(),
                ring_speed: g.wild(),
                life: g.wild(),
                rain: g.wild(),
                radius: g.wild(),
                rainbow: g.next().is_multiple_of(2),
                gradient_on: g.next().is_multiple_of(2),
                color_by: g.pick(&[
                    ColorBy::Progress,
                    ColorBy::Distance,
                    ColorBy::Random,
                    ColorBy::Position,
                ]),
                mode: g.pick(&[AudioMode::Level, AudioMode::Bars, AudioMode::Spectrum]),
                axis: g.pick(&[Axis::X, Axis::Y, Axis::Radius]),
                sensitivity: g.wild(),
                blend: g.pick(&BLENDS.map(|b| b.0)),
                opacity: g.wild(),
                drive: g.pick(&DRIVES.map(|d| d.0)),
                drive_amount: g.wild(),
                kinds: (0..g.next() % 25)
                    .map(|_| g.pick(&KINDS.map(|k| k.0)))
                    .collect(),
            })
            .collect();
        Draft { layers }
    }

    #[test]
    fn editor_round_trip_is_always_valid() {
        // Every built-in survives the editor unchanged.
        for e in Effect::ALL {
            let def = builtin(e).unwrap();
            let draft = Draft::from_def(&def);
            assert_eq!(draft.to_def(), def, "{e:?}");
            assert_eq!(Draft::from_def(&draft.to_def()), draft);
        }
        // Any editor state, however wild, gives a valid definition, and going through
        // the editor again changes nothing.
        let mut g = Gen(0xC0FF_EE11);
        for _ in 0..5000 {
            let draft = random_draft(&mut g);
            let def = draft.to_def();
            def.validate().unwrap();
            let again = Draft::from_def(&def);
            assert_eq!(again.to_def(), def);
            assert_eq!(Draft::from_def(&again.to_def()), again);
        }
    }

    #[test]
    fn gradient_fills_survive_the_editor() {
        for kind in [
            SourceKind::Breath,
            SourceKind::Sparkle,
            SourceKind::Ripple,
            SourceKind::Reactive,
            SourceKind::Audio,
        ] {
            let draft = LayerDraft {
                kind,
                gradient_on: true,
                rainbow: true,
                color_by: ColorBy::Random,
                stops: crate::gradient_ui::preset("Rainbow"),
                ..LayerDraft::default()
            };
            let layer = draft.to_layer();
            let fill = layer.source.fill().expect("fill kept");
            assert_eq!(
                (fill.stops.len(), fill.by),
                (7, ColorBy::Random),
                "{kind:?}"
            );
            let def = EffectDef {
                layers: vec![layer],
            };
            def.validate().unwrap();
            assert_eq!(def.format_version(), 2);
            assert_eq!(Draft::from_def(&def).to_def(), def, "{kind:?}");
        }
        // Off again: no fill, format 1.
        let draft = LayerDraft {
            kind: SourceKind::Reactive,
            ..LayerDraft::default()
        };
        assert!(draft.to_layer().source.fill().is_none());
    }

    #[test]
    fn switching_kind_keeps_other_values() {
        let def = builtin(Effect::Ripple).unwrap();
        let mut draft = Draft::from_def(&def);
        let rain = draft.layers[1].rain;
        draft.layers[1].kind = SourceKind::Gradient;
        draft.to_def().validate().unwrap();
        draft.layers[1].kind = SourceKind::Ripple;
        assert_eq!(draft.layers[1].rain, rain);
        assert_eq!(draft.to_def(), def);
    }
}
