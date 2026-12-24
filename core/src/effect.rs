//! User-made and built-in effects as a declarative layer stack (ADR-017), rendered from
//! one per-frame input struct (ADR-018).
//!
//! Every source is a total, stateless, allocation-free function of an LED's canvas
//! position, a per-LED seed and the [`Frame`]. Nothing accumulates between frames, so
//! the studio preview matches the hardware and a restarted worker loses nothing.
//! Definitions come from strangers' files and from medium-integrity processes, so
//! [`EffectDef::validate`] range-checks every number before anything renders.

use crate::{Effect, Kind, Rgb, average};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};

pub const MAX_LAYERS: usize = 8;
/// Layers a scene may stack on top of any effect (`Scene::overlays`).
pub const MAX_OVERLAYS: usize = 4;
/// Colour stops in one gradient. Format 1 allowed 8; more need format 2 (ADR-028).
pub const MAX_STOPS: usize = 16;
/// Stops a format 1 file may carry.
pub const V1_STOPS: usize = 8;
/// Key events kept in a frame (the agent's ring size).
pub const MAX_KEYS: usize = 16;
/// Audio spectrum bands from the audio helper.
pub const BANDS: usize = 16;
/// Key events older than this are ignored everywhere.
pub const KEY_WINDOW_MS: u64 = 5000;
/// A beat's flash has faded below one colour step after this long.
pub const BEAT_WINDOW_MS: u64 = 1500;

/// An effect: 1 to 8 layers, bottom first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectDef {
    pub layers: Vec<Layer>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    pub source: Source,
    #[serde(default)]
    pub blend: Blend,
    #[serde(default = "one")]
    pub opacity: f32,
    /// Opacity follows an input (music or typing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive: Option<Drive>,
    /// Device kinds this layer applies to; empty means all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<Kind>,
}

fn one() -> f32 {
    1.0
}

/// A colour: one of the scene's two pickers, or fixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Paint {
    Primary,
    Accent,
    Rgb(Rgb),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stop {
    /// Position 0..1 along the gradient.
    pub at: f32,
    pub color: Paint,
}

/// Where on a [`Fill`] gradient a light takes its colour from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorBy {
    /// How far along the event is: a key glow fading, a ring spreading, a star
    /// twinkling, the next colour each breath; for music, how loud it is.
    #[default]
    Progress,
    /// Distance from the event's middle: the pressed key, across a ring's width; the
    /// middle of the desk for stars, breathing and music.
    Distance,
    /// A random point for each press, ring, star, breath or light.
    Random,
    /// Where the light sits on the desk, left to right (for music bars, along the bars).
    Position,
}

/// A gradient that colours a key glow, ring, star, breath or music layer in place of
/// its single colour (format 2, ADR-028).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fill {
    pub stops: Vec<Stop>,
    #[serde(default)]
    pub by: ColorBy,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Blend {
    #[default]
    Normal,
    Add,
    Multiply,
    Screen,
    Lighten,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Linear,
    Radial,
    Angular,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Wrap {
    Repeat,
    Mirror,
    Clamp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AudioMode {
    /// The whole layer pulses with the overall level.
    Level,
    /// Each position shows the band under it.
    Bars,
    /// Like bars, coloured from `color` (lows) to `accent` (highs).
    Spectrum,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Axis {
    X,
    Y,
    Radius,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Input {
    Level,
    Bass,
    Mid,
    Treble,
    Beat,
    Keys,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Drive {
    pub input: Input,
    /// 0: no effect; 1: opacity fully follows the input.
    pub amount: f32,
}

/// What a layer draws. Format 1; a new kind needs a new format version (ADR-021).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Source {
    Solid {
        color: Paint,
    },
    Breath {
        color: Paint,
        /// Seconds per breath.
        #[serde(default = "breath_period")]
        period: f32,
        /// Colours from a gradient instead of `color`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gradient: Option<Fill>,
    },
    Wave {
        a: Paint,
        b: Paint,
        #[serde(default = "one")]
        scale: f32,
        /// Seconds per wave.
        #[serde(default = "wave_period")]
        period: f32,
    },
    Spectrum {
        #[serde(default = "one")]
        scale: f32,
        #[serde(default = "spectrum_period")]
        period: f32,
    },
    Aurora {
        a: Paint,
        b: Paint,
    },
    Screen,
    Gradient {
        stops: Vec<Stop>,
        shape: Shape,
        /// Direction in degrees for linear gradients.
        #[serde(default)]
        angle: f32,
        #[serde(default = "one")]
        scale: f32,
        /// Gradient lengths per second.
        #[serde(default)]
        scroll: f32,
        wrap: Wrap,
    },
    Noise {
        stops: Vec<Stop>,
        #[serde(default = "noise_scale")]
        scale: f32,
        #[serde(default = "one")]
        speed: f32,
    },
    /// Starlight: per-LED twinkles.
    Sparkle {
        color: Paint,
        background: Paint,
        /// Share of LEDs lit at any moment, 0..1.
        density: f32,
        /// Twinkles per second per LED slot.
        rate: f32,
        /// Colours from a gradient instead of `color`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gradient: Option<Fill>,
    },
    /// Rings from key presses, plus optional ambient drops.
    Ripple {
        color: Paint,
        background: Paint,
        /// Ring thickness in canvas widths.
        width: f32,
        /// Ring growth in canvas widths per second.
        speed: f32,
        /// Seconds a ring lives.
        life: f32,
        /// Ambient drops per second when nobody types (0 = none).
        #[serde(default)]
        rain: f32,
        /// Each ring gets its own colour instead of `color`.
        #[serde(default, skip_serializing_if = "is_false")]
        rainbow: bool,
        /// Colours from a gradient instead of `color`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gradient: Option<Fill>,
    },
    /// Pressed keys light up and fade out where they sit on the desk.
    Reactive {
        color: Paint,
        background: Paint,
        /// Glow radius around the key, in canvas widths.
        #[serde(default = "reactive_radius")]
        radius: f32,
        /// Seconds the glow takes to fade.
        #[serde(default = "reactive_life")]
        life: f32,
        /// Each press gets its own colour instead of `color`.
        #[serde(default, skip_serializing_if = "is_false")]
        rainbow: bool,
        /// Colours from a gradient instead of `color`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gradient: Option<Fill>,
    },
    Audio {
        mode: AudioMode,
        axis: Axis,
        color: Paint,
        accent: Paint,
        background: Paint,
        #[serde(default = "one")]
        sensitivity: f32,
        /// Colours from a gradient instead of `color`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gradient: Option<Fill>,
    },
}

fn breath_period() -> f32 {
    4.0
}
fn wave_period() -> f32 {
    6.0
}
fn spectrum_period() -> f32 {
    10.0
}
fn reactive_radius() -> f32 {
    0.05
}
fn reactive_life() -> f32 {
    0.9
}
fn is_false(v: &bool) -> bool {
    !*v
}
fn noise_scale() -> f32 {
    3.0
}

/// One key press, in canvas coordinates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KeyEvent {
    pub at_ms: u64,
    pub x: f32,
    pub y: f32,
}

/// Smoothed, gain-normalised music levels (0..1) from the audio helper.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Audio {
    pub level: f32,
    pub bass: f32,
    pub mid: f32,
    pub treble: f32,
    pub bands: [f32; BANDS],
    /// `now_ms` clock time of the last beat; 0 = none.
    pub beat_ms: u64,
}

impl Audio {
    /// Whether music still shows at `now_ms`: something plays, or the last beat's flash
    /// has not faded yet.
    pub fn audible(&self, now_ms: u64) -> bool {
        self.level > 0.0
            || (self.beat_ms != 0 && now_ms.saturating_sub(self.beat_ms) < BEAT_WINDOW_MS)
    }
}

/// Everything an effect may read in one frame.
#[derive(Clone, Copy, Debug)]
pub struct Frame<'a> {
    /// Shared effect clock, seconds ([`crate::clock_secs`]).
    pub time: f32,
    /// Wall clock in ms, for exact event ages.
    pub now_ms: u64,
    pub grid: &'a [Rgb],
    /// Screen colour per light of the device being rendered, already averaged and
    /// smoothed ([`crate::screen::Follower`]). Empty: sampled from `grid`.
    pub lights: &'a [Rgb],
    pub keys: &'a [KeyEvent],
    pub audio: Audio,
}

impl<'a> Frame<'a> {
    /// A frame with only the clock (no screen, keys or music).
    pub fn at(time: f32, now_ms: u64) -> Frame<'static> {
        Frame {
            time,
            now_ms,
            grid: &[],
            lights: &[],
            keys: &[],
            audio: Audio::default(),
        }
    }
}

/// One LED to sample.
#[derive(Clone, Copy, Debug)]
pub struct Led {
    pub x: f32,
    pub y: f32,
    /// Stable per-LED number (device and index), for sparkle.
    pub seed: u32,
    pub kind: Kind,
    /// Half-size of the screen area this LED samples.
    pub spread: [f32; 2],
    /// The screen colour of this LED when it is already known.
    pub screen: Option<Rgb>,
}

impl Led {
    /// The part of the screen this LED samples, `[x0, y0, x1, y1]`.
    pub fn screen_area(&self) -> [f32; 4] {
        let (x, y) = (self.x.clamp(0.0, 1.0), self.y.clamp(0.0, 1.0));
        let s = self.spread;
        [x - s[0], y - s[1], x + s[0], y + s[1]]
    }
}

/// What a program reads, so workers can sleep when nothing can change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Needs {
    pub clock: bool,
    pub screen: bool,
    pub keys: bool,
    pub audio: bool,
}

impl Needs {
    fn any_input(self) -> bool {
        self.clock || self.screen || self.keys || self.audio
    }

    /// What either of two programs reads.
    pub fn union(self, other: Needs) -> Needs {
        Needs {
            clock: self.clock || other.clock,
            screen: self.screen || other.screen,
            keys: self.keys || other.keys,
            audio: self.audio || other.audio,
        }
    }
}

// -------------------------------------------------------------------------------------
// Validation

fn check(name: &str, v: f32, lo: f32, hi: f32) -> Result<(), String> {
    if v.is_finite() && (lo..=hi).contains(&v) {
        Ok(())
    } else {
        Err(format!("{name} must be between {lo} and {hi}"))
    }
}

/// Checks a stop list: 2 to [`MAX_STOPS`] stops, each at 0..1.
pub fn check_stops(stops: &[Stop]) -> Result<(), String> {
    if !(2..=MAX_STOPS).contains(&stops.len()) {
        return Err(format!("a gradient needs 2 to {MAX_STOPS} colour stops"));
    }
    stops
        .iter()
        .try_for_each(|s| check("stop position", s.at, 0.0, 1.0))
}

impl Source {
    /// The gradient fill of a key, ring, star, breath or music layer.
    pub fn fill(&self) -> Option<&Fill> {
        match self {
            Source::Breath { gradient, .. }
            | Source::Sparkle { gradient, .. }
            | Source::Ripple { gradient, .. }
            | Source::Reactive { gradient, .. }
            | Source::Audio { gradient, .. } => gradient.as_ref(),
            _ => None,
        }
    }

    /// The lowest effect file format that can hold this source (ADR-028).
    pub fn format_version(&self) -> u32 {
        let long = |stops: &[Stop]| stops.len() > V1_STOPS;
        let v2 = match self {
            Source::Gradient { stops, .. } | Source::Noise { stops, .. } => long(stops),
            other => other.fill().is_some(),
        };
        if v2 { 2 } else { 1 }
    }
}

impl EffectDef {
    /// Accepts a definition only when every number is finite and in range.
    pub fn validate(&self) -> Result<(), String> {
        self.validate_up_to(MAX_LAYERS)
    }

    /// The lowest effect file format that can hold this definition: 2 when any layer
    /// uses a gradient fill or more than [`V1_STOPS`] stops, else 1 (ADR-028).
    pub fn format_version(&self) -> u32 {
        self.layers
            .iter()
            .map(|l| l.source.format_version())
            .max()
            .unwrap_or(1)
    }

    /// [`EffectDef::validate`] with a different layer cap: a scene's effect plus its
    /// overlays renders as one stack of up to `MAX_LAYERS + MAX_OVERLAYS` layers.
    fn validate_up_to(&self, max: usize) -> Result<(), String> {
        if !(1..=max).contains(&self.layers.len()) {
            return Err(format!("an effect needs 1 to {max} layers"));
        }
        for (i, layer) in self.layers.iter().enumerate() {
            layer
                .validate()
                .map_err(|e| format!("layer {}: {e}", i + 1))?;
        }
        Ok(())
    }

    /// The scene inputs this definition reads.
    pub fn needs(&self) -> Needs {
        let mut n = Needs::default();
        for layer in &self.layers {
            match &layer.source {
                Source::Solid { .. } => {}
                Source::Screen => n.screen = true,
                Source::Gradient { scroll, .. } => n.clock |= *scroll != 0.0,
                Source::Noise { speed, .. } => n.clock |= *speed != 0.0,
                Source::Ripple { rain, .. } => {
                    n.keys = true;
                    n.clock |= *rain > 0.0;
                }
                Source::Reactive { .. } => n.keys = true,
                Source::Audio { .. } => n.audio = true,
                _ => n.clock = true,
            }
            match layer.drive.map(|d| d.input) {
                Some(Input::Keys) => n.keys = true,
                Some(_) => n.audio = true,
                None => {}
            }
        }
        n
    }
}

impl Layer {
    pub fn validate(&self) -> Result<(), String> {
        check("opacity", self.opacity, 0.0, 1.0)?;
        if let Some(d) = self.drive {
            check("drive amount", d.amount, 0.0, 1.0)?;
        }
        if self.kinds.len() > 16 {
            return Err("too many device kinds".into());
        }
        if let Some(fill) = self.source.fill() {
            check_stops(&fill.stops)?;
        }
        match &self.source {
            Source::Solid { .. } | Source::Aurora { .. } | Source::Screen => Ok(()),
            Source::Breath { period, .. } => check("breath period", *period, 0.5, 30.0),
            Source::Wave { scale, period, .. } => {
                check("scale", *scale, 0.1, 10.0)?;
                check("period", *period, 0.5, 60.0)
            }
            Source::Spectrum { scale, period } => {
                check("scale", *scale, 0.1, 10.0)?;
                check("period", *period, 0.5, 120.0)
            }
            Source::Gradient {
                stops,
                angle,
                scale,
                scroll,
                ..
            } => {
                check_stops(stops)?;
                check("angle", *angle, -360.0, 360.0)?;
                check("scale", *scale, 0.1, 10.0)?;
                check("scroll", *scroll, -4.0, 4.0)
            }
            Source::Noise {
                stops,
                scale,
                speed,
            } => {
                check_stops(stops)?;
                check("scale", *scale, 0.1, 20.0)?;
                check("speed", *speed, 0.0, 4.0)
            }
            Source::Sparkle { density, rate, .. } => {
                check("density", *density, 0.0, 1.0)?;
                check("rate", *rate, 0.05, 10.0)
            }
            Source::Ripple {
                width,
                speed,
                life,
                rain,
                ..
            } => {
                check("ring width", *width, 0.005, 0.3)?;
                check("ring speed", *speed, 0.05, 3.0)?;
                check("ring life", *life, 0.1, 5.0)?;
                check("rain", *rain, 0.0, 10.0)
            }
            Source::Reactive { radius, life, .. } => {
                check("glow radius", *radius, 0.01, 0.5)?;
                check("fade time", *life, 0.1, 5.0)
            }
            Source::Audio { sensitivity, .. } => check("sensitivity", *sensitivity, 0.1, 4.0),
        }
    }
}

// -------------------------------------------------------------------------------------
// Built-in effects

fn single(source: Source) -> EffectDef {
    EffectDef {
        layers: vec![Layer {
            source,
            blend: Blend::Normal,
            opacity: 1.0,
            drive: None,
            kinds: Vec::new(),
        }],
    }
}

fn layer(source: Source, blend: Blend, opacity: f32) -> Layer {
    Layer {
        source,
        blend,
        opacity,
        drive: None,
        kinds: Vec::new(),
    }
}

const BLACK: Paint = Paint::Rgb([0, 0, 0]);

/// The built-in effects as definitions. `Custom` has none (it renders the scene's own).
pub fn builtin(effect: Effect) -> Option<EffectDef> {
    use Paint::{Accent, Primary};
    Some(match effect {
        Effect::Solid => single(Source::Solid { color: Primary }),
        Effect::Breath => single(Source::Breath {
            color: Primary,
            period: breath_period(),
            gradient: None,
        }),
        Effect::Wave => single(Source::Wave {
            a: Primary,
            b: Accent,
            scale: 1.0,
            period: wave_period(),
        }),
        Effect::Spectrum => single(Source::Spectrum {
            scale: 1.0,
            period: spectrum_period(),
        }),
        Effect::Aurora => single(Source::Aurora {
            a: Primary,
            b: Accent,
        }),
        Effect::Screen => single(Source::Screen),
        Effect::Off => single(Source::Solid { color: BLACK }),
        Effect::Starlight => EffectDef {
            layers: vec![
                layer(Source::Solid { color: Accent }, Blend::Normal, 0.16),
                layer(
                    Source::Sparkle {
                        color: Primary,
                        background: BLACK,
                        density: 0.35,
                        rate: 0.6,
                        gradient: None,
                    },
                    Blend::Lighten,
                    1.0,
                ),
            ],
        },
        Effect::Ripple => EffectDef {
            layers: vec![
                layer(Source::Solid { color: Accent }, Blend::Normal, 0.14),
                layer(
                    Source::Ripple {
                        color: Primary,
                        background: BLACK,
                        width: 0.035,
                        speed: 0.55,
                        life: 1.4,
                        rain: 0.6,
                        rainbow: false,
                        gradient: None,
                    },
                    Blend::Lighten,
                    1.0,
                ),
            ],
        },
        Effect::Reactive => EffectDef {
            layers: vec![
                layer(Source::Solid { color: Accent }, Blend::Normal, 0.14),
                layer(
                    Source::Reactive {
                        color: Primary,
                        background: BLACK,
                        radius: reactive_radius(),
                        life: reactive_life(),
                        rainbow: false,
                        gradient: None,
                    },
                    Blend::Lighten,
                    1.0,
                ),
            ],
        },
        Effect::Music => EffectDef {
            layers: vec![
                layer(Source::Solid { color: Accent }, Blend::Normal, 0.10),
                layer(
                    Source::Audio {
                        mode: AudioMode::Spectrum,
                        axis: Axis::X,
                        color: Primary,
                        accent: Accent,
                        background: BLACK,
                        sensitivity: 1.0,
                        gradient: None,
                    },
                    Blend::Lighten,
                    1.0,
                ),
                Layer {
                    drive: Some(Drive {
                        input: Input::Beat,
                        amount: 1.0,
                    }),
                    ..layer(Source::Solid { color: Primary }, Blend::Screen, 0.35)
                },
            ],
        },
        Effect::Custom => return None,
    })
}

// -------------------------------------------------------------------------------------
// Program: a definition with colours bound, ready to sample

/// A resolved effect: colours bound to the scene's pickers, ready to sample per LED.
#[derive(Clone, Debug)]
pub struct Program {
    layers: Vec<Prepared>,
    speed: f32,
    needs: Needs,
}

#[derive(Clone, Debug)]
struct Prepared {
    source: Ready,
    blend: Blend,
    opacity: f32,
    drive: Option<Drive>,
    kinds: Vec<Kind>,
}

/// The colour of a key, ring, star, breath or music layer, resolved.
#[derive(Clone, Debug)]
enum Tint {
    One(Rgb),
    /// A saturated colour per press or ring.
    Rainbow,
    Ramp(Vec<(f32, Rgb)>, ColorBy),
}

impl Tint {
    /// The colour for an event. `progress`, `distance` and `random` are 0..1 for this
    /// event; `rainbow` is the event's rainbow colour; `x` is the LED's place.
    fn pick(&self, progress: f32, distance: f32, random: f32, rainbow: Rgb, x: f32) -> Rgb {
        match self {
            Tint::One(c) => *c,
            Tint::Rainbow => rainbow,
            Tint::Ramp(stops, by) => ramp(
                stops,
                match by {
                    ColorBy::Progress => progress,
                    ColorBy::Distance => distance,
                    ColorBy::Random => random,
                    ColorBy::Position => x,
                }
                .clamp(0.0, 1.0),
            ),
        }
    }
}

#[derive(Clone, Debug)]
enum Ready {
    Solid(Rgb),
    Breath(Tint, f32),
    Wave(Rgb, Rgb, f32, f32),
    Spectrum(f32, f32),
    Aurora(Rgb, Rgb),
    Screen,
    Gradient {
        stops: Vec<(f32, Rgb)>,
        shape: Shape,
        dir: (f32, f32),
        scale: f32,
        scroll: f32,
        wrap: Wrap,
    },
    Noise {
        stops: Vec<(f32, Rgb)>,
        scale: f32,
        speed: f32,
    },
    Sparkle {
        tint: Tint,
        background: Rgb,
        density: f32,
        rate: f32,
    },
    Ripple {
        tint: Tint,
        background: Rgb,
        width: f32,
        speed: f32,
        life: f32,
        rain: f32,
    },
    Reactive {
        tint: Tint,
        background: Rgb,
        radius: f32,
        life: f32,
    },
    Audio {
        mode: AudioMode,
        axis: Axis,
        color: Rgb,
        accent: Rgb,
        background: Rgb,
        sensitivity: f32,
        ramp: Option<(Vec<(f32, Rgb)>, ColorBy)>,
    },
}

impl Program {
    /// Binds `def` to the scene colours. An invalid definition renders black.
    pub fn new(def: &EffectDef, primary: Rgb, accent: Rgb, speed: f32) -> Program {
        if def.validate_up_to(MAX_LAYERS + MAX_OVERLAYS).is_err() {
            return Program::black();
        }
        let paint = |p: Paint| match p {
            Paint::Primary => primary,
            Paint::Accent => accent,
            Paint::Rgb(c) => c,
        };
        let stops = |s: &[Stop]| {
            let mut v: Vec<(f32, Rgb)> = s.iter().map(|s| (s.at, paint(s.color))).collect();
            v.sort_by(|a, b| a.0.total_cmp(&b.0));
            v
        };
        let tint = |color: Paint, rainbow: bool, fill: &Option<Fill>| match fill {
            Some(f) => Tint::Ramp(stops(&f.stops), f.by),
            None if rainbow => Tint::Rainbow,
            None => Tint::One(paint(color)),
        };
        let layers = def
            .layers
            .iter()
            .map(|l| Prepared {
                source: match &l.source {
                    Source::Solid { color } => Ready::Solid(paint(*color)),
                    Source::Breath {
                        color,
                        period,
                        gradient,
                    } => Ready::Breath(tint(*color, false, gradient), *period),
                    Source::Wave {
                        a,
                        b,
                        scale,
                        period,
                    } => Ready::Wave(paint(*a), paint(*b), *scale, *period),
                    Source::Spectrum { scale, period } => Ready::Spectrum(*scale, *period),
                    Source::Aurora { a, b } => Ready::Aurora(paint(*a), paint(*b)),
                    Source::Screen => Ready::Screen,
                    Source::Gradient {
                        stops: s,
                        shape,
                        angle,
                        scale,
                        scroll,
                        wrap,
                    } => {
                        let (sin, cos) = angle.to_radians().sin_cos();
                        Ready::Gradient {
                            stops: stops(s),
                            shape: *shape,
                            dir: (cos, sin),
                            scale: *scale,
                            scroll: *scroll,
                            wrap: *wrap,
                        }
                    }
                    Source::Noise {
                        stops: s,
                        scale,
                        speed,
                    } => Ready::Noise {
                        stops: stops(s),
                        scale: *scale,
                        speed: *speed,
                    },
                    Source::Sparkle {
                        color,
                        background,
                        density,
                        rate,
                        gradient,
                    } => Ready::Sparkle {
                        tint: tint(*color, false, gradient),
                        background: paint(*background),
                        density: *density,
                        rate: *rate,
                    },
                    Source::Ripple {
                        color,
                        background,
                        width,
                        speed,
                        life,
                        rain,
                        rainbow,
                        gradient,
                    } => Ready::Ripple {
                        tint: tint(*color, *rainbow, gradient),
                        background: paint(*background),
                        width: *width,
                        speed: *speed,
                        life: *life,
                        rain: *rain,
                    },
                    Source::Reactive {
                        color,
                        background,
                        radius,
                        life,
                        rainbow,
                        gradient,
                    } => Ready::Reactive {
                        tint: tint(*color, *rainbow, gradient),
                        background: paint(*background),
                        radius: *radius,
                        life: *life,
                    },
                    Source::Audio {
                        mode,
                        axis,
                        color,
                        accent: a,
                        background,
                        sensitivity,
                        gradient,
                    } => Ready::Audio {
                        mode: *mode,
                        axis: *axis,
                        color: paint(*color),
                        accent: paint(*a),
                        background: paint(*background),
                        sensitivity: *sensitivity,
                        ramp: gradient.as_ref().map(|f| (stops(&f.stops), f.by)),
                    },
                },
                blend: l.blend,
                opacity: l.opacity,
                drive: l.drive,
                kinds: l.kinds.clone(),
            })
            .collect();
        Program {
            layers,
            speed: if speed.is_finite() { speed } else { 1.0 },
            needs: def.needs(),
        }
    }

    /// Renders black (Off, missing custom effect, invalid definition).
    pub fn black() -> Program {
        Program {
            layers: Vec::new(),
            speed: 1.0,
            needs: Needs::default(),
        }
    }

    pub fn needs(&self) -> Needs {
        self.needs
    }

    /// Whether output changes with time alone, given this frame: clock-driven effects
    /// always; key-driven ones while a recent press is still visible; music while the
    /// helper reports sound. Screen colours change only with a new grid, which the caller
    /// is told about, so they do not count here.
    pub fn animated(&self, frame: &Frame) -> bool {
        let n = self.needs;
        n.clock
            || (n.keys
                && frame
                    .keys
                    .iter()
                    .any(|k| frame.now_ms.saturating_sub(k.at_ms) < KEY_WINDOW_MS))
            || (n.audio && frame.audio.audible(frame.now_ms))
    }

    /// Whether the output depends on anything at all beyond the scene.
    pub fn is_static(&self) -> bool {
        !self.needs.any_input()
    }

    /// Colour at one LED before brightness.
    pub fn sample(&self, led: &Led, frame: &Frame) -> Rgb {
        let t = frame.time * self.speed;
        let mut out = [0u8; 3];
        for layer in &self.layers {
            if !layer.kinds.is_empty() && !layer.kinds.contains(&led.kind) {
                continue;
            }
            let mut opacity = layer.opacity;
            if let Some(d) = layer.drive {
                let v = drive_value(d.input, frame);
                opacity *= 1.0 - d.amount + d.amount * v;
            }
            if opacity <= 0.0 {
                continue;
            }
            let src = layer.source.color(led, t, frame);
            out = compose(out, src, layer.blend, opacity);
        }
        out
    }
}

fn drive_value(input: Input, frame: &Frame) -> f32 {
    let a = &frame.audio;
    match input {
        Input::Level => a.level,
        Input::Bass => a.bass,
        Input::Mid => a.mid,
        Input::Treble => a.treble,
        Input::Beat => {
            if a.beat_ms == 0 {
                0.0
            } else {
                let age = frame.now_ms.saturating_sub(a.beat_ms) as f32 / 1000.0;
                (-age / 0.18).exp()
            }
        }
        Input::Keys => frame
            .keys
            .iter()
            .map(|k| {
                let age = frame.now_ms.saturating_sub(k.at_ms) as f32 / 1000.0;
                (-age / 0.45).exp()
            })
            .fold(0.0, f32::max),
    }
    .clamp(0.0, 1.0)
}

fn compose(dst: Rgb, src: Rgb, blend: Blend, opacity: f32) -> Rgb {
    if blend == Blend::Normal && opacity >= 1.0 {
        return src;
    }
    let k = opacity.clamp(0.0, 1.0);
    std::array::from_fn(|i| {
        let (d, s) = (f32::from(dst[i]), f32::from(src[i]));
        let v = match blend {
            Blend::Normal => d + (s - d) * k,
            Blend::Add => d + s * k,
            Blend::Multiply => d * (1.0 - k + k * s / 255.0),
            Blend::Screen => 255.0 - (255.0 - d) * (255.0 - s * k) / 255.0,
            Blend::Lighten => d + (d.max(s) - d) * k,
        };
        v.round().clamp(0.0, 255.0) as u8
    })
}

pub(crate) fn mix(a: Rgb, b: Rgb, k: f32) -> Rgb {
    let k = k.clamp(0.0, 1.0);
    std::array::from_fn(|i| (a[i] as f32 * (1.0 - k) + b[i] as f32 * k).round() as u8)
}

pub(crate) fn spectrum(h: f32) -> Rgb {
    let h = h.rem_euclid(1.0) * 6.0;
    [0.0, 4.0, 2.0].map(|p| {
        let v = (((h + p) % 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
        (30.0 + 225.0 * v) as u8
    })
}

/// The colour of a stop list at `p` (0..1), `paint` resolving the scene colours: what
/// the renderer shows there. Black for an empty list. For previews.
pub fn gradient_at(stops: &[Stop], paint: impl Fn(Paint) -> Rgb, p: f32) -> Rgb {
    let mut v: Vec<(f32, Rgb)> = stops.iter().map(|s| (s.at, paint(s.color))).collect();
    if v.is_empty() {
        return [0; 3];
    }
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    ramp(
        &v,
        if p.is_finite() {
            p.clamp(0.0, 1.0)
        } else {
            0.0
        },
    )
}

fn ramp(stops: &[(f32, Rgb)], p: f32) -> Rgb {
    let first = stops[0];
    if p <= first.0 {
        return first.1;
    }
    for w in stops.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if p <= b {
            let k = if b > a { (p - a) / (b - a) } else { 1.0 };
            return mix(ca, cb, k);
        }
    }
    stops[stops.len() - 1].1
}

/// 32-bit integer hash (lowbias32), uniform enough for twinkles and drops.
pub fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^ (x >> 16)
}

fn unit(x: u32) -> f32 {
    (hash(x) >> 8) as f32 / (1u32 << 24) as f32
}

fn value_noise(x: f32, y: f32, z: f32) -> f32 {
    let corner = |ix: i32, iy: i32, iz: i32| {
        unit(
            (ix as u32).wrapping_mul(0x9E37_79B1)
                ^ (iy as u32).wrapping_mul(0x85EB_CA77)
                ^ (iz as u32).wrapping_mul(0xC2B2_AE3D),
        )
    };
    let (x0, y0, z0) = (x.floor(), y.floor(), z.floor());
    let s = |v: f32| v * v * (3.0 - 2.0 * v);
    let (fx, fy, fz) = (s(x - x0), s(y - y0), s(z - z0));
    let (ix, iy, iz) = (x0 as i32, y0 as i32, z0 as i32);
    let lerp = |a: f32, b: f32, k: f32| a + (b - a) * k;
    let plane = |iz: i32| {
        lerp(
            lerp(corner(ix, iy, iz), corner(ix + 1, iy, iz), fx),
            lerp(corner(ix, iy + 1, iz), corner(ix + 1, iy + 1, iz), fx),
            fy,
        )
    };
    lerp(plane(iz), plane(iz + 1), fz)
}

/// A stable random 0..1 per key press.
fn press_random(at_ms: u64) -> f32 {
    unit(hash(at_ms as u32 ^ (at_ms >> 32) as u32))
}

/// A stable, saturated colour per key press.
fn press_colour(at_ms: u64) -> Rgb {
    spectrum(press_random(at_ms))
}

/// Distance from the middle of the desk: 0 there, about 1 at the edges.
fn centre_distance(x: f32, y: f32) -> f32 {
    (canvas_distance(x, y, 0.5, 0.5) * 2.0).min(1.0)
}

fn ramp_at(stops: &[(f32, Rgb)], p: f32) -> Rgb {
    ramp(stops, p.clamp(0.0, 1.0))
}

/// Distance on the canvas with x in canvas widths and y scaled to the same unit.
fn canvas_distance(ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let dx = ax - bx;
    let dy = (ay - by) / crate::CANVAS_ASPECT;
    (dx * dx + dy * dy).sqrt()
}

fn ring(dist: f32, age: f32, width: f32, speed: f32, life: f32) -> f32 {
    if !(0.0..life).contains(&age) {
        return 0.0;
    }
    let off = (dist - age * speed) / width;
    let fade = 1.0 - age / life;
    (-off * off).exp() * fade * fade
}

impl Ready {
    fn color(&self, led: &Led, t: f32, frame: &Frame) -> Rgb {
        let (x, y) = (led.x, led.y);
        match *self {
            Ready::Solid(c) => c,
            Ready::Breath(ref tint, period) => {
                // A new breath starts at the dark point, so its colour changes unseen.
                let n = (t / period + 0.5).floor();
                let c = match tint {
                    // Each breath shows the next stop's own colour (stops are sorted).
                    Tint::Ramp(stops, ColorBy::Progress) if !stops.is_empty() => {
                        stops[n.rem_euclid(stops.len() as f32) as usize % stops.len()].1
                    }
                    _ => {
                        let random = unit(n as i64 as u32 ^ 0x2545_F491);
                        tint.pick(0.0, centre_distance(x, y), random, [0; 3], x)
                    }
                };
                mix([0; 3], c, 0.53 + 0.47 * (TAU * t / period).cos())
            }
            Ready::Wave(a, b, scale, period) => mix(
                a,
                b,
                0.5 + 0.5 * ((x * 0.89 * scale + y * 0.25 * scale - t / period) * TAU).sin(),
            ),
            Ready::Spectrum(scale, period) => {
                spectrum(x * 0.7 * scale + y * 0.17 * scale - t / period)
            }
            Ready::Aurora(a, b) => {
                let k = 0.5 + 0.5 * (x * 6.2 + t * 0.85 + (y * 5.1 + t * 0.7).cos()).sin();
                let intensity = 0.76 + 0.24 * (x * 5.8 - y * 4.7 + t).sin();
                mix([0; 3], mix(a, b, k), intensity)
            }
            Ready::Screen => led
                .screen
                .unwrap_or_else(|| average(frame.grid, led.screen_area())),
            Ready::Gradient {
                ref stops,
                shape,
                dir,
                scale,
                scroll,
                wrap,
            } => {
                let (cx, cy) = (x - 0.5, (y - 0.5) / crate::CANVAS_ASPECT);
                let raw = match shape {
                    Shape::Linear => (cx * dir.0 + cy * dir.1) + 0.5,
                    Shape::Radial => (cx * cx + cy * cy).sqrt() * 2.0,
                    Shape::Angular => cy.atan2(cx) / TAU + 0.5,
                };
                let p = raw * scale - t * scroll;
                let p = match wrap {
                    Wrap::Repeat => p.rem_euclid(1.0),
                    Wrap::Mirror => 1.0 - ((p.rem_euclid(2.0)) - 1.0).abs(),
                    Wrap::Clamp => p.clamp(0.0, 1.0),
                };
                ramp(stops, p)
            }
            Ready::Noise {
                ref stops,
                scale,
                speed,
            } => {
                let n = value_noise(x * scale * 1.7, y * scale, t * speed * 0.35);
                ramp(stops, n)
            }
            Ready::Sparkle {
                ref tint,
                background,
                density,
                rate,
            } => {
                // Each LED runs its own slot clock with a random phase; in a lit slot it
                // fades in and out once.
                let phase = unit(led.seed ^ 0x51ED_270B);
                let pos = t * rate + phase * 7.0;
                let slot = pos.floor();
                let frac = pos - slot;
                let lit = unit(led.seed.wrapping_mul(31) ^ (slot as i64 as u32)) < density;
                if lit {
                    let env = (PI * frac).sin();
                    let random = unit(led.seed ^ (slot as i64 as u32).wrapping_mul(0x9E37_79B9));
                    let c = tint.pick(frac, centre_distance(x, y), random, [255; 3], x);
                    mix(background, c, env * env)
                } else {
                    background
                }
            }
            Ready::Ripple {
                ref tint,
                background,
                width,
                speed,
                life,
                rain,
            } => {
                // The strongest ring at this LED decides its colour.
                let mut best = (0.0f32, [0u8; 3]);
                for key in frame.keys.iter().take(MAX_KEYS) {
                    let age = frame.now_ms.saturating_sub(key.at_ms) as f32 / 1000.0;
                    let d = canvas_distance(x, y, key.x, key.y);
                    let v = ring(d, age, width, speed, life);
                    if v > best.0 {
                        let across = 0.5 + (d - age * speed) / (4.0 * width);
                        let c = tint.pick(
                            age / life,
                            across,
                            press_random(key.at_ms),
                            press_colour(key.at_ms),
                            x,
                        );
                        best = (v, c);
                    }
                }
                if rain > 0.0 {
                    // Up to three overlapping ambient drops, each in its own lane.
                    let period = 3.0 / rain;
                    for lane in 0..3u32 {
                        let pos = t / period + lane as f32 / 3.0;
                        let slot = pos.floor() as i64 as u32;
                        let id = slot.wrapping_mul(3).wrapping_add(lane);
                        let (dx, dy) = (unit(id ^ 0xA341_316C), unit(id ^ 0xC801_3EA4));
                        let age = (pos - pos.floor()) * period;
                        let d = canvas_distance(x, y, dx, dy);
                        let drop_life = life.min(period);
                        let v = ring(d, age, width, speed, drop_life) * 0.8;
                        if v > best.0 {
                            let across = 0.5 + (d - age * speed) / (4.0 * width);
                            let random = unit(id ^ 0x5BD1_E995);
                            let c = tint.pick(age / drop_life, across, random, spectrum(random), x);
                            best = (v, c);
                        }
                    }
                }
                mix(background, best.1, best.0)
            }
            Ready::Reactive {
                ref tint,
                background,
                radius,
                life,
            } => {
                let mut best = (0.0f32, [0u8; 3]);
                for key in frame.keys.iter().take(MAX_KEYS) {
                    let age = frame.now_ms.saturating_sub(key.at_ms) as f32 / 1000.0;
                    if age >= life {
                        continue;
                    }
                    let dist = canvas_distance(x, y, key.x, key.y) / radius;
                    let near = (1.0 - dist).clamp(0.0, 1.0);
                    let fade = 1.0 - age / life;
                    let v = near * near * (3.0 - 2.0 * near) * fade * fade;
                    if v > best.0 {
                        let c = tint.pick(
                            age / life,
                            dist,
                            press_random(key.at_ms),
                            press_colour(key.at_ms),
                            x,
                        );
                        best = (v, c);
                    }
                }
                mix(background, best.1, best.0)
            }
            Ready::Audio {
                mode,
                axis,
                color,
                accent,
                background,
                sensitivity,
                ref ramp,
            } => {
                let a = &frame.audio;
                let p = match axis {
                    Axis::X => x,
                    Axis::Y => 1.0 - y,
                    Axis::Radius => canvas_distance(x, y, 0.5, 0.5) * 2.0,
                }
                .clamp(0.0, 0.999);
                let v = match mode {
                    AudioMode::Level => a.level,
                    AudioMode::Bars | AudioMode::Spectrum => {
                        let f = p * (BANDS - 1) as f32;
                        let i = f.floor() as usize;
                        a.bands[i] + (a.bands[(i + 1).min(BANDS - 1)] - a.bands[i]) * (f - i as f32)
                    }
                } * sensitivity;
                let hue = match ramp {
                    Some((stops, by)) => ramp_at(
                        stops,
                        match by {
                            ColorBy::Progress => v,
                            ColorBy::Distance => centre_distance(x, y),
                            ColorBy::Random => unit(led.seed ^ 0x68E3_1DA4),
                            // Level mode has no direction: across the desk.
                            ColorBy::Position if mode == AudioMode::Level => x,
                            ColorBy::Position => p,
                        },
                    ),
                    None if mode == AudioMode::Spectrum => mix(color, accent, p),
                    None => color,
                };
                mix(background, hue, v)
            }
        }
    }
}

/// Seed for an LED: device key hash plus index, stable across runs.
pub fn led_seed(device_key: &str, index: u32) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for b in device_key.bytes() {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    hash(h ^ index.wrapping_mul(0x9E37_79B9))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Effect;

    fn led(x: f32, y: f32, seed: u32) -> Led {
        Led {
            x,
            y,
            seed,
            kind: Kind::Keyboard,
            spread: [0.04, 0.07],
            screen: None,
        }
    }

    fn program(e: Effect) -> Program {
        Program::new(&builtin(e).unwrap(), [255, 40, 90], [10, 180, 250], 1.0)
    }

    #[test]
    fn effect_def_validation_rejects_out_of_range() {
        for e in Effect::ALL {
            builtin(e).unwrap().validate().unwrap();
        }
        let mut def = builtin(Effect::Ripple).unwrap();
        def.layers[0].opacity = 1.5;
        assert!(def.validate().is_err());
        let mut def = builtin(Effect::Starlight).unwrap();
        def.layers[1].opacity = f32::NAN;
        assert!(def.validate().is_err());
        assert!(EffectDef { layers: vec![] }.validate().is_err());
        let nine = EffectDef {
            layers: vec![builtin(Effect::Solid).unwrap().layers[0].clone(); 9],
        };
        assert!(nine.validate().is_err());
        let one_stop = single(Source::Gradient {
            stops: vec![Stop {
                at: 0.0,
                color: Paint::Primary,
            }],
            shape: Shape::Linear,
            angle: 0.0,
            scale: 1.0,
            scroll: 0.0,
            wrap: Wrap::Repeat,
        });
        assert!(one_stop.validate().is_err());
        // Invalid definitions render black instead of panicking.
        let mut bad = builtin(Effect::Wave).unwrap();
        bad.layers[0].opacity = -1.0;
        let p = Program::new(&bad, [255; 3], [255; 3], 1.0);
        assert_eq!(p.sample(&led(0.5, 0.5, 1), &Frame::at(1.0, 1000)), [0; 3]);
    }

    #[test]
    fn unknown_fields_and_kinds_are_refused() {
        let ok = r#"{"layers":[{"source":{"kind":"solid","color":"primary"}}]}"#;
        assert!(serde_json::from_str::<EffectDef>(ok).is_ok());
        let unknown_kind = r#"{"layers":[{"source":{"kind":"shader","code":"x"}}]}"#;
        assert!(serde_json::from_str::<EffectDef>(unknown_kind).is_err());
        let extra = r#"{"layers":[{"source":{"kind":"solid","color":"primary"},"evil":1}]}"#;
        assert!(serde_json::from_str::<EffectDef>(extra).is_err());
        let rgb = r#"{"layers":[{"source":{"kind":"solid","color":{"rgb":[1,2,3]}}}]}"#;
        let def: EffectDef = serde_json::from_str(rgb).unwrap();
        assert_eq!(
            def.layers[0].source,
            Source::Solid {
                color: Paint::Rgb([1, 2, 3])
            }
        );
    }

    #[test]
    fn random_valid_defs_never_panic() {
        let mut s = 0x1234_5678u32;
        let mut next = || {
            s = hash(s.wrapping_add(0x9E37_79B9));
            s
        };
        let audio = Audio {
            level: 0.7,
            bass: 0.5,
            mid: 0.3,
            treble: 0.2,
            bands: [0.6; BANDS],
            beat_ms: 900,
        };
        let keys = [KeyEvent {
            at_ms: 950,
            x: 0.3,
            y: 0.7,
        }];
        let grid = vec![[40u8, 80, 120]; crate::GRID_CELLS];
        for _ in 0..10_000 {
            let mut f = |lo: f32, hi: f32| lo + (hi - lo) * (next() as f32 / u32::MAX as f32);
            let paint = |v: f32| match (v * 3.0) as u32 {
                0 => Paint::Primary,
                1 => Paint::Accent,
                _ => Paint::Rgb([200, 10, 30]),
            };
            let stops = vec![
                Stop {
                    at: 0.0,
                    color: paint(0.1),
                },
                Stop {
                    at: 0.6,
                    color: paint(0.9),
                },
            ];
            let fill = |on: f32, by: f32| {
                (on > 0.5).then(|| Fill {
                    stops: stops.clone(),
                    by: [
                        ColorBy::Progress,
                        ColorBy::Distance,
                        ColorBy::Random,
                        ColorBy::Position,
                    ][by as usize],
                })
            };
            let source = match (f(0.0, 12.0)) as u32 {
                0 => Source::Solid { color: paint(0.5) },
                1 => Source::Breath {
                    color: paint(0.2),
                    period: f(0.5, 30.0),
                    gradient: fill(f(0.0, 1.0), f(0.0, 3.99)),
                },
                2 => Source::Wave {
                    a: paint(0.1),
                    b: paint(0.7),
                    scale: f(0.1, 10.0),
                    period: f(0.5, 60.0),
                },
                3 => Source::Spectrum {
                    scale: f(0.1, 10.0),
                    period: f(0.5, 120.0),
                },
                4 => Source::Aurora {
                    a: paint(0.1),
                    b: paint(0.4),
                },
                5 => Source::Screen,
                6 => Source::Gradient {
                    stops,
                    shape: [Shape::Linear, Shape::Radial, Shape::Angular][(f(0.0, 2.99)) as usize],
                    angle: f(-360.0, 360.0),
                    scale: f(0.1, 10.0),
                    scroll: f(-4.0, 4.0),
                    wrap: [Wrap::Repeat, Wrap::Mirror, Wrap::Clamp][(f(0.0, 2.99)) as usize],
                },
                7 => Source::Noise {
                    stops,
                    scale: f(0.1, 20.0),
                    speed: f(0.0, 4.0),
                },
                8 => Source::Sparkle {
                    color: paint(0.1),
                    background: paint(0.9),
                    density: f(0.0, 1.0),
                    rate: f(0.05, 10.0),
                    gradient: fill(f(0.0, 1.0), f(0.0, 3.99)),
                },
                9 => Source::Ripple {
                    color: paint(0.1),
                    background: paint(0.9),
                    width: f(0.005, 0.3),
                    speed: f(0.05, 3.0),
                    life: f(0.1, 5.0),
                    rain: f(0.0, 10.0),
                    rainbow: f(0.0, 1.0) > 0.5,
                    gradient: fill(f(0.0, 1.0), f(0.0, 3.99)),
                },
                10 => Source::Reactive {
                    color: paint(0.3),
                    background: paint(0.9),
                    radius: f(0.01, 0.5),
                    life: f(0.1, 5.0),
                    rainbow: f(0.0, 1.0) > 0.5,
                    gradient: fill(f(0.0, 1.0), f(0.0, 3.99)),
                },
                _ => Source::Audio {
                    mode: [AudioMode::Level, AudioMode::Bars, AudioMode::Spectrum]
                        [(f(0.0, 2.99)) as usize],
                    axis: [Axis::X, Axis::Y, Axis::Radius][(f(0.0, 2.99)) as usize],
                    color: paint(0.2),
                    accent: paint(0.6),
                    background: paint(0.95),
                    sensitivity: f(0.1, 4.0),
                    gradient: fill(f(0.0, 1.0), f(0.0, 3.99)),
                },
            };
            let def = EffectDef {
                layers: vec![Layer {
                    source,
                    blend: [
                        Blend::Normal,
                        Blend::Add,
                        Blend::Multiply,
                        Blend::Screen,
                        Blend::Lighten,
                    ][(f(0.0, 4.99)) as usize],
                    opacity: f(0.0, 1.0),
                    drive: Some(Drive {
                        input: Input::Keys,
                        amount: f(0.0, 1.0),
                    }),
                    kinds: Vec::new(),
                }],
            };
            def.validate().unwrap();
            let p = Program::new(&def, [1, 2, 3], [250, 251, 252], f(0.1, 4.0));
            let frame = Frame {
                time: f(0.0, 86_400.0),
                now_ms: 1000,
                grid: &grid,
                lights: &[],
                keys: &keys,
                audio,
            };
            let _ = p.sample(&led(f(-0.5, 1.5), f(-0.5, 1.5), next()), &frame);
        }
    }

    #[test]
    fn sparkle_adjacent_leds_differ() {
        let p = program(Effect::Starlight);
        let frame = Frame::at(42.0, 0);
        let colors: Vec<Rgb> = (0..64)
            .map(|i| p.sample(&led(0.5, 0.5, led_seed("kb", i)), &frame))
            .collect();
        let distinct: std::collections::BTreeSet<Rgb> = colors.iter().copied().collect();
        assert!(distinct.len() > 8, "twinkles vary per LED: {distinct:?}");
        let later: Vec<Rgb> = (0..64)
            .map(|i| p.sample(&led(0.5, 0.5, led_seed("kb", i)), &Frame::at(43.3, 0)))
            .collect();
        assert_ne!(colors, later, "and over time");
    }

    #[test]
    fn reactive_glow_sits_on_the_key_and_fades() {
        let def = builtin(Effect::Reactive).unwrap();
        let p = Program::new(&def, [255, 0, 0], [0, 0, 0], 1.0);
        let keys = [KeyEvent {
            at_ms: 10_000,
            x: 0.3,
            y: 0.7,
        }];
        let at = |ms: u64, x: f32, y: f32| {
            let mut frame = Frame::at(0.0, ms);
            frame.keys = &keys;
            p.sample(
                &Led {
                    x,
                    y,
                    seed: 1,
                    kind: Kind::Keyboard,
                    spread: [0.0, 0.0],
                    screen: None,
                },
                &frame,
            )
        };
        let on_key = at(10_000, 0.3, 0.7);
        assert!(on_key[0] > 240, "pressed key is lit: {on_key:?}");
        assert!(at(10_400, 0.3, 0.7)[0] < on_key[0], "fades");
        assert_eq!(at(12_000, 0.3, 0.7), [0, 0, 0], "gone after the fade time");
        assert_eq!(at(10_000, 0.9, 0.1), [0, 0, 0], "far keys stay dark");
        assert!(p.needs().keys && !p.needs().clock);
        let mut rainbow = def.clone();
        if let Source::Reactive { rainbow: r, .. } = &mut rainbow.layers[1].source {
            *r = true;
        }
        assert_ne!(press_colour(10_000), press_colour(10_137));
        let json = serde_json::to_string(&rainbow).unwrap();
        assert!(json.contains("\"rainbow\":true"));
        assert_eq!(serde_json::from_str::<EffectDef>(&json).unwrap(), rainbow);
        assert!(!serde_json::to_string(&def).unwrap().contains("rainbow"));
    }

    fn red_to_blue(by: ColorBy) -> Option<Fill> {
        Some(Fill {
            stops: vec![
                Stop {
                    at: 0.0,
                    color: Paint::Rgb([255, 0, 0]),
                },
                Stop {
                    at: 1.0,
                    color: Paint::Rgb([0, 0, 255]),
                },
            ],
            by,
        })
    }

    fn glow(by: ColorBy) -> EffectDef {
        single(Source::Reactive {
            color: Paint::Rgb([0, 255, 0]),
            background: BLACK,
            radius: 0.5,
            life: 2.0,
            rainbow: true,
            gradient: red_to_blue(by),
        })
    }

    #[test]
    fn gradient_fills_colour_key_glows_by_progress_distance_random_and_place() {
        let keys = [
            KeyEvent {
                at_ms: 10_000,
                x: 0.5,
                y: 0.5,
            },
            KeyEvent {
                at_ms: 10_000 + 137,
                x: 0.5,
                y: 0.5,
            },
        ];
        let at = |def: &EffectDef, now_ms: u64, x: f32, n: usize| {
            let frame = Frame {
                keys: &keys[..n],
                ..Frame::at(now_ms as f32 / 1000.0, now_ms)
            };
            Program::new(def, [0; 3], [0; 3], 1.0).sample(&led(x, 0.5, 1), &frame)
        };
        // The gradient wins over the single colour and over rainbow.
        let fresh = at(&glow(ColorBy::Progress), 10_000, 0.5, 1);
        assert_eq!(fresh, [255, 0, 0], "start of the gradient on press");
        let late = at(&glow(ColorBy::Progress), 11_000, 0.5, 1);
        assert!(
            late[0] == late[2] && late[0] > 0 && late[1] == 0,
            "halfway: {late:?}"
        );
        let later = at(&glow(ColorBy::Progress), 11_500, 0.5, 1);
        assert!(later[2] > later[0], "mostly blue near the end: {later:?}");
        let centre = at(&glow(ColorBy::Distance), 10_000, 0.5, 1);
        let edge = at(&glow(ColorBy::Distance), 10_000, 0.85, 1);
        assert!(
            centre[0] > centre[2] && edge[2] > edge[0],
            "{centre:?} {edge:?}"
        );
        let left = at(&glow(ColorBy::Position), 10_000, 0.3, 1);
        let right = at(&glow(ColorBy::Position), 10_000, 0.7, 1);
        assert!(
            left[0] > left[2] && right[2] > right[0],
            "{left:?} {right:?}"
        );
        let one = at(&glow(ColorBy::Random), 10_137, 0.5, 1);
        let other = at(&glow(ColorBy::Random), 10_137, 0.5, 2);
        assert_ne!(one, other, "each press picks its own point");
        assert_eq!(one, at(&glow(ColorBy::Random), 10_137, 0.5, 1), "stable");
    }

    #[test]
    fn gradient_fills_colour_rings_stars_breaths_and_music() {
        let keys = [KeyEvent {
            at_ms: 10_000,
            x: 0.5,
            y: 0.5,
        }];
        let ripple = single(Source::Ripple {
            color: Paint::Rgb([0, 255, 0]),
            background: BLACK,
            width: 0.05,
            speed: 0.5,
            life: 2.0,
            rain: 0.0,
            rainbow: false,
            gradient: red_to_blue(ColorBy::Progress),
        });
        let frame = Frame {
            keys: &keys,
            ..Frame::at(11.0, 11_000)
        };
        // One second in, the ring is 0.5 out and halfway along the gradient.
        let c = Program::new(&ripple, [0; 3], [0; 3], 1.0).sample(&led(1.0, 0.5, 1), &frame);
        assert!(c[0] > 20 && c[0].abs_diff(c[2]) <= 2 && c[1] == 0, "{c:?}");

        // Breathing takes the next stop's own colour each breath, wherever the stops sit.
        let mut uneven = red_to_blue(ColorBy::Progress).unwrap();
        uneven.stops.insert(
            1,
            Stop {
                at: 0.2,
                color: Paint::Rgb([0, 0, 0]),
            },
        );
        uneven.stops[2].color = Paint::Rgb([0, 0, 255]);
        let breath = single(Source::Breath {
            color: Paint::Rgb([0, 255, 0]),
            period: 4.0,
            gradient: Some(uneven),
        });
        let p = Program::new(&breath, [0; 3], [0; 3], 1.0);
        let at = |t: f32| p.sample(&led(0.5, 0.5, 1), &Frame::at(t, 0));
        assert!(at(0.0)[0] > 200 && at(0.0)[2] == 0, "{:?}", at(0.0));
        assert_eq!(at(4.0), [0, 0, 0], "the middle stop exactly, not a blend");
        assert!(at(8.0)[2] > 200 && at(8.0)[0] == 0, "{:?}", at(8.0));
        assert_eq!(at(12.0), at(0.0), "wraps round");

        // Music: loud is the end of the gradient.
        let music = single(Source::Audio {
            mode: AudioMode::Level,
            axis: Axis::X,
            color: Paint::Rgb([0, 255, 0]),
            accent: Paint::Rgb([0, 255, 0]),
            background: BLACK,
            sensitivity: 1.0,
            gradient: red_to_blue(ColorBy::Progress),
        });
        let loud = Frame {
            audio: Audio {
                level: 1.0,
                ..Audio::default()
            },
            ..Frame::at(1.0, 1000)
        };
        let c = Program::new(&music, [0; 3], [0; 3], 1.0).sample(&led(0.5, 0.5, 1), &loud);
        assert_eq!(c, [0, 0, 255]);

        // Stars take their colour from the gradient, never the single colour.
        let stars = single(Source::Sparkle {
            color: Paint::Rgb([0, 255, 0]),
            background: BLACK,
            density: 1.0,
            rate: 1.0,
            gradient: red_to_blue(ColorBy::Random),
        });
        let p = Program::new(&stars, [0; 3], [0; 3], 1.0);
        for seed in 0..50 {
            let c = p.sample(&led(0.5, 0.5, seed), &Frame::at(3.3, 0));
            assert_eq!(c[1], 0, "{c:?}");
        }
    }

    #[test]
    fn gradient_fills_need_format_two_and_valid_stops() {
        for e in Effect::ALL {
            assert_eq!(builtin(e).unwrap().format_version(), 1, "{e:?}");
        }
        let def = glow(ColorBy::Random);
        assert_eq!(def.format_version(), 2);
        def.validate().unwrap();
        let json = serde_json::to_string(&def).unwrap();
        assert!(json.contains(r#""gradient":{"stops""#) && json.contains(r#""by":"random""#));
        assert_eq!(serde_json::from_str::<EffectDef>(&json).unwrap(), def);
        assert!(
            !serde_json::to_string(&builtin(Effect::Reactive).unwrap())
                .unwrap()
                .contains("gradient")
        );
        // `by` defaults to progress; unknown fields inside the fill are refused.
        let short = json.replace(r#","by":"random""#, "");
        let back = serde_json::from_str::<EffectDef>(&short).unwrap();
        assert_eq!(back.layers[0].source.fill().unwrap().by, ColorBy::Progress);
        assert!(
            serde_json::from_str::<EffectDef>(&json.replace(r#""by""#, r#""evil":1,"by""#))
                .is_err()
        );

        let mut bad = def.clone();
        if let Source::Reactive {
            gradient: Some(f), ..
        } = &mut bad.layers[0].source
        {
            f.stops.truncate(1);
        }
        assert!(bad.validate().is_err(), "a fill needs two stops");
        let gradient = |n: usize| {
            single(Source::Gradient {
                stops: (0..n)
                    .map(|i| Stop {
                        at: i as f32 / n as f32,
                        color: Paint::Primary,
                    })
                    .collect(),
                shape: Shape::Linear,
                angle: 0.0,
                scale: 1.0,
                scroll: 0.0,
                wrap: Wrap::Clamp,
            })
        };
        assert_eq!(gradient(V1_STOPS).format_version(), 1);
        assert_eq!(gradient(V1_STOPS + 1).format_version(), 2);
        gradient(MAX_STOPS).validate().unwrap();
        assert!(gradient(MAX_STOPS + 1).validate().is_err());
    }

    #[test]
    fn ripple_radius_follows_age() {
        let def = single(Source::Ripple {
            color: Paint::Rgb([255, 255, 255]),
            background: BLACK,
            width: 0.02,
            speed: 0.5,
            life: 2.0,
            rain: 0.0,
            rainbow: false,
            gradient: None,
        });
        let p = Program::new(&def, [0; 3], [0; 3], 1.0);
        let keys = [KeyEvent {
            at_ms: 10_000,
            x: 0.5,
            y: 0.5,
        }];
        let at = |now_ms: u64, x: f32| {
            let frame = Frame {
                keys: &keys,
                ..Frame::at(0.0, now_ms)
            };
            p.sample(&led(x, 0.5, 0), &frame)[0]
        };
        // After 0.4 s the ring is 0.2 canvas widths out.
        assert!(at(10_400, 0.7) > 150);
        assert!(at(10_400, 0.5) < 20);
        assert!(at(10_400, 0.9) < 20);
        // After 0.8 s it has moved to 0.4.
        assert!(at(10_800, 0.9) > at(10_800, 0.7));
        // Past its life nothing is left.
        assert_eq!(at(12_100, 0.5 + 1.05), 0);
        assert!(p.needs().keys && !p.needs().clock);
        assert!(!p.animated(&Frame::at(0.0, 99_000)));
    }

    #[test]
    fn audio_and_beat_drive_the_music_effect() {
        let p = program(Effect::Music);
        let quiet = Frame::at(1.0, 5000);
        let audio = Audio {
            level: 0.8,
            bands: [0.9; BANDS],
            beat_ms: 4990,
            ..Audio::default()
        };
        let loud = Frame {
            audio,
            ..Frame::at(1.0, 5000)
        };
        let q = p.sample(&led(0.2, 0.5, 0), &quiet);
        let l = p.sample(&led(0.2, 0.5, 0), &loud);
        assert!(l[0] > q[0] && l[2] > q[2], "{q:?} -> {l:?}");
        assert!(p.needs().audio);
        assert!(!p.animated(&quiet));
        // The last beat keeps the lights moving only until its flash has faded.
        let after = |now_ms| Frame {
            audio: Audio {
                beat_ms: 5000,
                ..Audio::default()
            },
            ..Frame::at(1.0, now_ms)
        };
        assert!(p.animated(&after(5100)));
        assert!(!p.animated(&after(5000 + BEAT_WINDOW_MS)));
    }

    #[test]
    fn layer_kinds_limit_where_a_layer_draws() {
        let mut def = builtin(Effect::Solid).unwrap();
        def.layers[0].kinds = vec![Kind::Mouse];
        let p = Program::new(&def, [9, 9, 9], [0; 3], 1.0);
        assert_eq!(p.sample(&led(0.5, 0.5, 0), &Frame::at(0.0, 0)), [0; 3]);
        let mouse = Led {
            kind: Kind::Mouse,
            ..led(0.5, 0.5, 0)
        };
        assert_eq!(p.sample(&mouse, &Frame::at(0.0, 0)), [9, 9, 9]);
    }

    #[test]
    fn blends_compose_as_documented() {
        assert_eq!(compose([10; 3], [200; 3], Blend::Normal, 1.0), [200; 3]);
        assert_eq!(compose([100; 3], [0; 3], Blend::Normal, 0.5), [50; 3]);
        assert_eq!(compose([200; 3], [100; 3], Blend::Add, 1.0), [255; 3]);
        assert_eq!(compose([200; 3], [0; 3], Blend::Multiply, 1.0), [0; 3]);
        assert_eq!(compose([0; 3], [255; 3], Blend::Screen, 1.0), [255; 3]);
        assert_eq!(compose([50; 3], [20; 3], Blend::Lighten, 1.0), [50; 3]);
    }

    /// Budget check (ADR-017): an 8-layer stack over 200 LEDs renders in under 150 us.
    /// Run with `cargo test --release -p chroma-core -- --ignored effect_frame_budget`.
    #[test]
    #[ignore]
    fn effect_frame_budget() {
        let stops = vec![
            Stop {
                at: 0.0,
                color: Paint::Primary,
            },
            Stop {
                at: 1.0,
                color: Paint::Accent,
            },
        ];
        let sources = [
            builtin(Effect::Aurora).unwrap().layers[0].source.clone(),
            Source::Noise {
                stops: stops.clone(),
                scale: 3.0,
                speed: 1.0,
            },
            builtin(Effect::Starlight).unwrap().layers[1].source.clone(),
            builtin(Effect::Ripple).unwrap().layers[1].source.clone(),
            builtin(Effect::Music).unwrap().layers[1].source.clone(),
            Source::Gradient {
                stops,
                shape: Shape::Angular,
                angle: 30.0,
                scale: 1.0,
                scroll: 0.2,
                wrap: Wrap::Mirror,
            },
            builtin(Effect::Wave).unwrap().layers[0].source.clone(),
            builtin(Effect::Spectrum).unwrap().layers[0].source.clone(),
        ];
        let def = EffectDef {
            layers: sources
                .into_iter()
                .map(|s| layer(s, Blend::Screen, 0.8))
                .collect(),
        };
        let p = Program::new(&def, [255, 40, 90], [10, 180, 250], 1.0);
        let keys: Vec<KeyEvent> = (0..16)
            .map(|i| KeyEvent {
                at_ms: 99_000 + i * 50,
                x: i as f32 / 16.0,
                y: 0.7,
            })
            .collect();
        let frame = Frame {
            keys: &keys,
            audio: Audio {
                level: 0.5,
                bands: [0.5; BANDS],
                beat_ms: 99_500,
                ..Audio::default()
            },
            ..Frame::at(123.4, 100_000)
        };
        let leds: Vec<Led> = (0..200)
            .map(|i| {
                led(
                    (i % 20) as f32 / 20.0,
                    (i / 20) as f32 / 10.0,
                    led_seed("bench", i),
                )
            })
            .collect();
        let mut sink = 0u32;
        let start = std::time::Instant::now();
        let rounds = 2000;
        for _ in 0..rounds {
            for l in &leds {
                sink = sink.wrapping_add(u32::from(p.sample(l, &frame)[0]));
            }
        }
        let per_frame = start.elapsed() / rounds;
        println!("8 layers x 200 LEDs: {per_frame:?} per frame ({sink})");
        assert!(per_frame.as_micros() < 150, "{per_frame:?}");
    }
}
