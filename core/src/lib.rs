//! Shared, device-agnostic model for OpenChroma.
//!
//! The engine owns hardware and publishes an [`Inventory`] of devices and their LED
//! layouts. The studio edits a [`Scene`] and sends it to the engine. Both sides render
//! LED colours with the same pure functions in [`scene`], so the studio preview is
//! exactly what the hardware shows.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod brand;
pub mod bus;
pub mod components;
pub mod effect;
pub mod ipc;
pub mod keys;
pub mod profiles;
pub mod scene;
pub mod screen;
pub mod storage;

pub use effect::{Audio, EffectDef, Frame, KeyEvent, Led, Needs, Program};
pub use scene::{Programs, average, clock_secs, map_point};
pub use storage::{LoadError, home, load, now_ms, save, set_home, with_settings_lock};

pub type Rgb = [u8; 3];

/// Counting allocator for allocation tests (test builds only). Counts per thread, so
/// parallel tests do not disturb each other.
#[cfg(test)]
pub(crate) mod test_alloc {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::Cell;

    thread_local!(static COUNT: Cell<u64> = const { Cell::new(0) });

    pub fn count() -> u64 {
        COUNT.with(Cell::get)
    }

    struct Counting;

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            let _ = COUNT.try_with(|c| c.set(c.get() + 1));
            unsafe { System.alloc(layout) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    #[global_allocator]
    static GLOBAL: Counting = Counting;
}

/// Screen sampling grid delivered by the capture helper (row-major, sRGB).
pub const GRID_WIDTH: usize = 32;
pub const GRID_HEIGHT: usize = 18;
pub const GRID_CELLS: usize = GRID_WIDTH * GRID_HEIGHT;
/// The desk canvas is a 16:9 surface; positions are fractions of it.
pub const CANVAS_ASPECT: f32 = 16.0 / 9.0;
pub const SCHEMA: u32 = 3;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Effect {
    Solid,
    Breath,
    #[default]
    Wave,
    Spectrum,
    Aurora,
    Screen,
    Off,
    /// Per-LED twinkles.
    Starlight,
    /// Rings from key presses, with gentle rain while idle.
    Ripple,
    /// Pressed keys glow and fade.
    Reactive,
    /// Follows what is playing.
    Music,
    /// The scene's own layer stack ([`Scene::custom`]).
    Custom,
}

impl Effect {
    /// The built-in effects, in gallery order. `Custom` is not listed: it is whatever
    /// the user made.
    pub const ALL: [Effect; 11] = [
        Effect::Solid,
        Effect::Breath,
        Effect::Wave,
        Effect::Spectrum,
        Effect::Aurora,
        Effect::Starlight,
        Effect::Ripple,
        Effect::Reactive,
        Effect::Music,
        Effect::Screen,
        Effect::Off,
    ];

    /// Whether colours change over time with no input at all (clock-driven).
    pub fn animated(self) -> bool {
        !matches!(
            self,
            Effect::Solid | Effect::Off | Effect::Music | Effect::Reactive | Effect::Custom
        )
    }

    pub fn label(self) -> &'static str {
        match self {
            Effect::Solid => "Solid",
            Effect::Breath => "Breathing",
            Effect::Wave => "Wave",
            Effect::Spectrum => "Spectrum",
            Effect::Aurora => "Aurora",
            Effect::Screen => "Screen ambience",
            Effect::Off => "Off",
            Effect::Starlight => "Starlight",
            Effect::Ripple => "Ripple",
            Effect::Reactive => "Reactive keys",
            Effect::Music => "Music",
            Effect::Custom => "Custom",
        }
    }

    /// Stable lowercase name for command lines and hotkeys.
    pub fn id(self) -> &'static str {
        match self {
            Effect::Solid => "solid",
            Effect::Breath => "breath",
            Effect::Wave => "wave",
            Effect::Spectrum => "spectrum",
            Effect::Aurora => "aurora",
            Effect::Screen => "screen",
            Effect::Off => "off",
            Effect::Starlight => "starlight",
            Effect::Ripple => "ripple",
            Effect::Reactive => "reactive",
            Effect::Music => "music",
            Effect::Custom => "custom",
        }
    }

    pub fn from_id(id: &str) -> Option<Effect> {
        Effect::ALL
            .into_iter()
            .chain([Effect::Custom])
            .find(|e| e.id().eq_ignore_ascii_case(id) || e.label().eq_ignore_ascii_case(id))
    }
}

/// Position of a device part on the desk canvas. `x`/`y` are the centre as fractions
/// of canvas width/height, `rotation` is in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub rotation: f32,
}

impl Default for Placement {
    fn default() -> Self {
        Self {
            x: 0.5,
            y: 0.5,
            scale: 1.0,
            rotation: 0.0,
        }
    }
}

/// Per-device user settings, keyed by [`DeviceInfo::key`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSettings {
    pub enabled: bool,
    /// Multiplier applied after the scene brightness.
    pub brightness: f32,
    /// Fixed colour for this device regardless of the effect.
    pub color_override: Option<Rgb>,
    /// LED counts for user-configurable parts such as ARGB headers, keyed by part key.
    pub strip_lengths: BTreeMap<String, u16>,
    /// Optional per-LED screen rectangle `[x0, y0, x1, y1]` (display fractions) used by
    /// the Screen effect, keyed by the LED index within the device.
    pub screen_regions: BTreeMap<u32, [f32; 4]>,
    /// Painted LEDs (LED index within the device to colour). A painted LED beats the
    /// effect; Off still wins.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub led_colors: BTreeMap<u32, Rgb>,
    /// Fans and strips plugged into adjustable parts, keyed by part key, in wire order.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub components: BTreeMap<String, Vec<components::Component>>,
    /// Red, green and blue gains (0..=1) that match this device's LEDs to the others,
    /// e.g. memory whose green and red dies outshine its blue.
    #[serde(skip_serializing_if = "is_neutral_balance")]
    pub balance: [f32; 3],
    /// Show the same colours as this device (its key): each part takes the other
    /// device's place on the canvas, so side-by-side sticks or fans move as one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follow: Option<String>,
    /// Per part (keyed by part key): show the same colours as another part, given as
    /// `"<device key>/<part key>"`, e.g. fans on a header matching the board logo.
    /// Wins over `follow` for that part.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub part_follow: BTreeMap<String, String>,
    /// Per part (keyed by part key): the order its LEDs read red, green and blue in.
    /// Fans and strips on ARGB headers differ; a wrong order shows wrong colours.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub color_order: BTreeMap<String, ColorOrder>,
    /// Per part: red, green and blue gains (0..=1) for fans that tint differently from
    /// the rest, applied on top of the device's balance.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub part_balance: BTreeMap<String, [f32; 3]>,
    /// Per part: the most power its LEDs may draw together, as a share (0.1..=1) of all
    /// of them at full white. A long fan chain sags at full load and blue fades first,
    /// so mixed colours turn green or yellow; over the limit the part dims as a whole.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub power_limit: BTreeMap<String, f32>,
    /// This device's own effect instead of the main one (speakers on screen ambience
    /// while everything else plays aurora). Off still turns everything off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<DeviceLook>,
}

/// The order an LED reads its three colour bytes in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorOrder {
    #[default]
    Rgb,
    Grb,
    Rbg,
    Brg,
    Bgr,
    Gbr,
}

impl ColorOrder {
    pub const ALL: [ColorOrder; 6] = [
        ColorOrder::Rgb,
        ColorOrder::Grb,
        ColorOrder::Rbg,
        ColorOrder::Brg,
        ColorOrder::Bgr,
        ColorOrder::Gbr,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ColorOrder::Rgb => "RGB",
            ColorOrder::Grb => "GRB",
            ColorOrder::Rbg => "RBG",
            ColorOrder::Brg => "BRG",
            ColorOrder::Bgr => "BGR",
            ColorOrder::Gbr => "GBR",
        }
    }

    /// The bytes to send so an LED with this order shows `color`.
    pub fn encode(self, [r, g, b]: Rgb) -> Rgb {
        match self {
            ColorOrder::Rgb => [r, g, b],
            ColorOrder::Grb => [g, r, b],
            ColorOrder::Rbg => [r, b, g],
            ColorOrder::Brg => [b, r, g],
            ColorOrder::Bgr => [b, g, r],
            ColorOrder::Gbr => [g, b, r],
        }
    }
}

/// Hardware corrections per part, applied to a wire-order `frame` just before it goes
/// to the device (the studio shows the colours as meant): colour balance, then the
/// power limit, then the colour order.
pub fn apply_part_output(info: &DeviceInfo, settings: &DeviceSettings, frame: &mut [Rgb]) {
    if settings.color_order.is_empty()
        && settings.part_balance.is_empty()
        && settings.power_limit.is_empty()
    {
        return;
    }
    let mut start = 0;
    for part in &info.parts {
        let end = (start + part.points.len()).min(frame.len());
        let leds = &mut frame[start..end];
        start = end;
        if let Some(gains) = settings.part_balance.get(&part.key)
            && *gains != NEUTRAL_BALANCE
        {
            for c in leds.iter_mut() {
                for i in 0..3 {
                    c[i] = (f32::from(c[i]) * gains[i].clamp(0.0, 1.0)).round() as u8;
                }
            }
        }
        if let Some(&limit) = settings.power_limit.get(&part.key)
            && limit < 1.0
        {
            let budget = limit.clamp(0.1, 1.0) * 765.0 * leds.len() as f32;
            let load: f32 = leds
                .iter()
                .map(|c| c.iter().map(|&v| f32::from(v)).sum::<f32>())
                .sum();
            if load > budget {
                let k = budget / load;
                for c in leds.iter_mut() {
                    *c = c.map(|v| (f32::from(v) * k).round() as u8);
                }
            }
        }
        if let Some(&order) = settings.color_order.get(&part.key)
            && order != ColorOrder::Rgb
        {
            for c in leds.iter_mut() {
                *c = order.encode(*c);
            }
        }
    }
}

/// An effect that plays on one device only, with its own colours and speed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceLook {
    pub effect: Effect,
    pub color: Rgb,
    pub accent: Rgb,
    pub speed: f32,
    /// The layer stack when `effect` is `Custom`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom: Option<EffectDef>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub custom_name: String,
    /// Keep the main on-top layers (key ripples, a soft key light) over this effect.
    pub on_top: bool,
}

impl Default for DeviceLook {
    fn default() -> Self {
        let scene = Scene::default();
        Self {
            effect: Effect::Screen,
            color: scene.color,
            accent: scene.accent,
            speed: 1.0,
            custom: None,
            custom_name: String::new(),
            on_top: true,
        }
    }
}

/// No colour correction.
pub const NEUTRAL_BALANCE: [f32; 3] = [1.0; 3];

fn is_neutral_balance(balance: &[f32; 3]) -> bool {
    *balance == NEUTRAL_BALANCE
}

impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            brightness: 1.0,
            color_override: None,
            strip_lengths: BTreeMap::new(),
            screen_regions: BTreeMap::new(),
            led_colors: BTreeMap::new(),
            components: BTreeMap::new(),
            balance: NEUTRAL_BALANCE,
            follow: None,
            part_follow: BTreeMap::new(),
            color_order: BTreeMap::new(),
            part_balance: BTreeMap::new(),
            power_limit: BTreeMap::new(),
            look: None,
        }
    }
}

/// What to do after N idle minutes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IdleAction {
    #[default]
    Off,
    Dim,
}

/// Global keyboard shortcuts, as text such as `"Ctrl+Alt+L"`. Unbound by default.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub lighting: String,
    pub next_profile: String,
    pub previous_profile: String,
    pub brighter: String,
    pub dimmer: String,
}

impl Hotkeys {
    pub fn any(&self) -> bool {
        [
            &self.lighting,
            &self.next_profile,
            &self.previous_profile,
            &self.brighter,
            &self.dimmer,
        ]
        .iter()
        .any(|s| !s.trim().is_empty())
    }
}

/// Switch to `profile` while a program with this executable name is in front.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppRule {
    /// File name only, compared without case (`game.exe`).
    pub exe: String,
    pub profile: String,
}

/// App-wide preferences (not part of any profile).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// Show the notification-area icon.
    pub tray_icon: bool,
    /// Closing the window keeps lighting running (else it quits OpenChroma).
    pub close_keeps_running: bool,
    /// The one-time "still running in the tray" note was shown.
    pub close_hint_shown: bool,
    pub hotkeys: Hotkeys,
    pub rules: Vec<AppRule>,
    pub off_on_display_off: bool,
    pub off_on_lock: bool,
    /// 0 = never.
    pub idle_minutes: u32,
    pub idle_action: IdleAction,
    /// Automation (rules, lock, idle) temporarily paused by the user.
    pub automation_paused: bool,
    /// Opt-in community library. Off: no code path opens a connection.
    pub community_enabled: bool,
    /// `https://` URL or local folder of a community index.
    pub community_index: String,
    pub first_run_done: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            tray_icon: true,
            close_keeps_running: true,
            close_hint_shown: false,
            hotkeys: Hotkeys::default(),
            rules: Vec::new(),
            off_on_display_off: true,
            off_on_lock: false,
            idle_minutes: 0,
            idle_action: IdleAction::Off,
            automation_paused: false,
            community_enabled: false,
            community_index: String::new(),
            first_run_done: false,
        }
    }
}

impl AppSettings {
    /// Whether any automation (rules, lock, display, idle) is configured.
    pub fn automation(&self) -> bool {
        !self.rules.is_empty()
            || self.off_on_lock
            || self.off_on_display_off
            || self.idle_minutes > 0
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.rules.len() > 64 {
            return Err("Too many app rules".into());
        }
        if self.idle_minutes > 24 * 60 {
            return Err("Idle time is out of range".into());
        }
        let long = self
            .rules
            .iter()
            .any(|r| r.exe.len() > 260 || r.profile.chars().count() > 64);
        if long || self.community_index.len() > 2048 {
            return Err("A rule or the library address is too long".into());
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scene {
    pub effect: Effect,
    pub color: Rgb,
    pub accent: Rgb,
    pub brightness: f32,
    pub speed: f32,
    /// Screen effect temporal smoothing time constant.
    pub smoothing_ms: u32,
    /// Screen effect: fade over cuts, low frame rates and flicker ([`screen::Motion::guard`]).
    #[serde(skip_serializing_if = "is_true")]
    pub flicker_guard: bool,
    /// Display index for the Screen effect.
    pub display: usize,
    /// Keyed `"<device key>/<part key>"`.
    pub placements: BTreeMap<String, Placement>,
    pub devices: BTreeMap<String, DeviceSettings>,
    /// The layer stack rendered when `effect` is `Custom`. Embedded, so the engine and
    /// profiles never depend on library files.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom: Option<EffectDef>,
    /// Display name of the custom effect (library item name).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub custom_name: String,
    /// Layers drawn on top of whatever effect is chosen (key ripples over a rainbow,
    /// starlight over aurora). Up to `effect::MAX_OVERLAYS`; they survive effect changes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overlays: Vec<effect::Layer>,
}

/// Persisted settings. Only the studio writes this file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema: u32,
    pub enabled: bool,
    pub scene: Scene,
    pub profiles: BTreeMap<String, Scene>,
    pub active_profile: String,
    pub revision: u64,
    pub app: AppSettings,
    /// User names for devices, keyed by device key. Global across profiles.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub device_names: BTreeMap<String, String>,
    /// Drive devices whose protocol is known but untested on real hardware.
    pub experimental_devices: bool,
    /// Fewer lighting updates for slower PCs (opt-in; full rate by default).
    pub power_saver: bool,
    /// Turn an ASUS board's "RGB LED" power item back on at engine start when Armoury
    /// Crate left it off (it keeps every board light dark). Stored in the board; never
    /// turned off by OpenChroma. On by default.
    #[serde(skip_serializing_if = "is_true")]
    pub asus_board_switch: bool,
    /// Gradients the user saved by name, offered wherever a gradient is edited.
    /// Global across profiles, like device names.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub gradients: Vec<SavedGradient>,
}

/// Saves `stops` under `name` in `list`, replacing a gradient of the same name (case
/// ignored). Returns an error the user can act on.
pub fn save_gradient(
    list: &mut Vec<SavedGradient>,
    name: &str,
    stops: &[effect::Stop],
) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give the gradient a name".into());
    }
    if name.chars().count() > MAX_GRADIENT_NAME {
        return Err(format!("Keep names under {MAX_GRADIENT_NAME} characters"));
    }
    if name.chars().any(char::is_control) {
        return Err("Names can't contain line breaks or tabs".into());
    }
    effect::check_stops(stops)?;
    let saved = SavedGradient {
        name: name.to_string(),
        stops: stops.to_vec(),
    };
    if let Some(g) = list.iter_mut().find(|g| g.name.eq_ignore_ascii_case(name)) {
        *g = saved;
        return Ok(());
    }
    if list.len() >= MAX_SAVED_GRADIENTS {
        return Err(format!(
            "You can keep {MAX_SAVED_GRADIENTS} gradients; delete one first"
        ));
    }
    list.push(saved);
    Ok(())
}

/// A named gradient the user saved from the gradient editor.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedGradient {
    pub name: String,
    pub stops: Vec<effect::Stop>,
}

/// Most gradients a user can save.
pub const MAX_SAVED_GRADIENTS: usize = 48;
/// Longest gradient name, in characters.
pub const MAX_GRADIENT_NAME: usize = 32;

fn is_true(v: &bool) -> bool {
    *v
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            enabled: true,
            scene: Scene::default(),
            profiles: BTreeMap::new(),
            active_profile: String::new(),
            revision: 0,
            app: AppSettings::default(),
            device_names: BTreeMap::new(),
            experimental_devices: false,
            power_saver: false,
            asus_board_switch: true,
            gradients: Vec::new(),
        }
    }
}

/// Longest user name for a device, in characters.
pub const MAX_DEVICE_NAME: usize = 48;
/// Most devices that can carry a user name.
pub const MAX_DEVICE_NAMES: usize = 256;

/// Checks a user name for a device: at most [`MAX_DEVICE_NAME`] characters and no
/// control characters (line breaks, tabs). Empty is allowed and means the model name.
pub fn check_device_name(name: &str) -> Result<(), String> {
    if name.chars().count() > MAX_DEVICE_NAME {
        return Err(format!("Keep names under {MAX_DEVICE_NAME} characters"));
    }
    if name.chars().any(char::is_control) {
        return Err("Names can't contain line breaks or tabs".into());
    }
    Ok(())
}

impl Config {
    /// The name a user sees for a device: their own name, else the model name.
    pub fn device_name<'a>(&'a self, device: &'a DeviceInfo) -> &'a str {
        self.device_names
            .get(&device.key)
            .map(String::as_str)
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(&device.name)
    }

    /// Sets (or with an empty name, clears) the user name of the device `key`. Names
    /// live outside the profiles, so every profile shows the same name. Returns whether
    /// anything changed.
    pub fn set_device_name(&mut self, key: &str, name: &str) -> Result<bool, String> {
        let name = name.trim();
        check_device_name(name)?;
        if name.is_empty() {
            return Ok(self.device_names.remove(key).is_some());
        }
        if self.device_names.get(key).map(String::as_str) == Some(name) {
            return Ok(false);
        }
        if !self.device_names.contains_key(key) && self.device_names.len() >= MAX_DEVICE_NAMES {
            return Err("Too many named devices".into());
        }
        self.device_names.insert(key.to_string(), name.to_string());
        Ok(true)
    }

    /// Checks the user's device names (as loaded from disk).
    pub fn validate_device_names(&self) -> Result<(), String> {
        if self.device_names.len() > MAX_DEVICE_NAMES {
            return Err("Too many named devices".into());
        }
        for (key, name) in &self.device_names {
            if key.len() > 256 {
                return Err("A named device has a key that is too long".into());
            }
            check_device_name(name)?;
        }
        Ok(())
    }

    /// Checks the user's saved gradients (as loaded from disk).
    pub fn validate_gradients(&self) -> Result<(), String> {
        if self.gradients.len() > MAX_SAVED_GRADIENTS {
            return Err("Too many saved gradients".into());
        }
        for g in &self.gradients {
            if g.name.trim().is_empty()
                || g.name.chars().count() > MAX_GRADIENT_NAME
                || g.name.chars().any(char::is_control)
            {
                return Err("A saved gradient has an invalid name".into());
            }
            effect::check_stops(&g.stops)
                .map_err(|e| format!("Saved gradient \"{}\": {e}", g.name))?;
        }
        Ok(())
    }

    /// Saves `stops` under `name` (see [`save_gradient`]).
    pub fn save_gradient(&mut self, name: &str, stops: &[effect::Stop]) -> Result<(), String> {
        save_gradient(&mut self.gradients, name, stops)
    }

    /// The live control message for the engine.
    pub fn control(&self) -> Control {
        Control {
            revision: self.revision,
            enabled: self.enabled,
            scene: self.scene.clone(),
            experimental: self.experimental_devices,
            power_saver: self.power_saver,
        }
    }
}

/// Live scene sent from the studio to the engine.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Control {
    pub revision: u64,
    pub enabled: bool,
    pub scene: Scene,
    /// Drive experimental devices (ADR-024).
    pub experimental: bool,
    /// Cap updates at [`SAVER_FRAME_MS`] (memory at twice that).
    pub power_saver: bool,
}

/// Frame time in power saver mode: 30 updates a second.
pub const SAVER_FRAME_MS: u64 = 33;

/// Temporary automation on top of the user's scene; never saved (ADR-016).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Override {
    pub revision: u64,
    /// Shown to the user: "PC locked", "Display off", "Idle", "game.exe" is never sent;
    /// per-app looks say "App rule: <profile>".
    pub reason: String,
    /// Lighting forced off (`Some(false)`); combined with the user's switch by AND.
    pub enabled: Option<bool>,
    /// Brightness multiplier 0..1.
    pub dim: Option<f32>,
    /// Effect, colours and speed to show instead of the user's.
    pub look: Option<Scene>,
}

impl Override {
    pub fn is_active(&self) -> bool {
        self.enabled.is_some() || self.dim.is_some() || self.look.is_some()
    }

    /// The scene and switch the engine renders: layout and per-device settings from
    /// the user; effect, colours, speed and on-top layers from `look`; brightness
    /// times `dim`.
    pub fn compose(&self, scene: &Scene, enabled: bool) -> (Scene, bool) {
        let mut out = scene.clone();
        if let Some(look) = &self.look {
            out.effect = look.effect;
            out.color = look.color;
            out.accent = look.accent;
            out.speed = look.speed;
            out.brightness = look.brightness;
            out.smoothing_ms = look.smoothing_ms;
            out.flicker_guard = look.flicker_guard;
            out.display = look.display;
            out.custom = look.custom.clone();
            out.custom_name = look.custom_name.clone();
            out.overlays = look.overlays.clone();
        }
        if let Some(dim) = self.dim.filter(|d| d.is_finite()) {
            out.brightness = (out.brightness * dim.clamp(0.0, 1.0)).clamp(0.0, 1.0);
        }
        (out, enabled && self.enabled.unwrap_or(true))
    }
}

/// A persistent user choice from the tray or a hotkey (ADR-016).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Command {
    SetLighting(bool),
    ToggleLighting,
    Profile(String),
    NextProfile,
    PreviousProfile,
    /// Brightness step, e.g. +0.1 or -0.1.
    Brightness(f32),
    PauseAutomation(bool),
}

impl Command {
    /// Applies the command to settings. Returns whether anything changed.
    pub fn apply(&self, cfg: &mut Config) -> bool {
        profiles::ensure(cfg);
        match self {
            Command::SetLighting(on) => std::mem::replace(&mut cfg.enabled, *on) != *on,
            Command::ToggleLighting => {
                cfg.enabled = !cfg.enabled;
                true
            }
            Command::Profile(name) => name != &cfg.active_profile && profiles::switch(cfg, name),
            Command::NextProfile | Command::PreviousProfile => {
                let names: Vec<String> = cfg.profiles.keys().cloned().collect();
                if names.len() < 2 {
                    return false;
                }
                let at = names
                    .iter()
                    .position(|n| n == &cfg.active_profile)
                    .unwrap_or(0);
                let next = if matches!(self, Command::NextProfile) {
                    (at + 1) % names.len()
                } else {
                    (at + names.len() - 1) % names.len()
                };
                profiles::switch(cfg, &names[next])
            }
            Command::Brightness(step) => {
                if !step.is_finite() {
                    return false;
                }
                let b = (cfg.scene.brightness + step).clamp(0.05, 1.0);
                let changed = (b - cfg.scene.brightness).abs() > f32::EPSILON;
                cfg.scene.brightness = b;
                profiles::sync_active(cfg);
                changed
            }
            Command::PauseAutomation(paused) => {
                std::mem::replace(&mut cfg.app.automation_paused, *paused) != *paused
            }
        }
    }
}

/// A command with a sequence number, as sent on the `command` channel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandMsg {
    pub seq: u64,
    pub command: Command,
}

/// What the active effect reads, published by the engine on change (ADR-016 item 5).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NeedsMsg {
    pub keys: bool,
    pub audio: bool,
}

/// Agent state for the settings screen.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentStatus {
    pub pid: u32,
    pub version: String,
    /// Hotkeys Windows refused (taken by another program).
    pub failed_hotkeys: Vec<String>,
    /// Key capture registered right now.
    pub capture: bool,
    pub tray: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioStatus {
    /// Off, Starting, Running, Recovering, Unavailable.
    pub state: String,
    pub level: f32,
    pub restarts: u64,
    pub helper_ram_mb: f32,
    pub error: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Keyboard,
    Mouse,
    Speaker,
    Motherboard,
    Strip,
    Monitor,
    Headset,
    Gpu,
    Memory,
    #[default]
    Generic,
}

/// A physically separate lighting area of a device that the user places on the desk.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PartInfo {
    pub key: String,
    pub name: String,
    pub kind: Kind,
    /// Size on the canvas at scale 1, as fractions of canvas width/height.
    pub extent: [f32; 2],
    /// Default placement when the user has not moved the part.
    pub home: Placement,
    /// Half-size of the screen area each LED samples under the Screen effect, in
    /// display fractions.
    pub spread: [f32; 2],
    /// LED positions in part-local coordinates (0..1), in wire order.
    pub points: Vec<[f32; 2]>,
    /// Whether the user can change the LED count (ARGB headers).
    pub adjustable: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceInfo {
    /// Stable identity used for settings: model plus instance suffix.
    pub key: String,
    pub model: String,
    pub name: String,
    pub vendor: String,
    pub kind: Kind,
    /// Transport details for diagnostics, without device paths.
    pub detail: String,
    pub parts: Vec<PartInfo>,
    /// Driven by a protocol not yet tested on this model (ADR-024).
    pub experimental: bool,
}

impl DeviceInfo {
    pub fn led_count(&self) -> usize {
        self.parts.iter().map(|part| part.points.len()).sum()
    }

    /// Index of LED `point` of part `part` within the device: parts in inventory order,
    /// points in wire order. This is the index [`Scene::render`] writes and the key of
    /// [`DeviceSettings::led_colors`] and [`DeviceSettings::screen_regions`].
    pub fn led_index(&self, part: usize, point: usize) -> Option<u32> {
        let target = self.parts.get(part)?;
        if point >= target.points.len() {
            return None;
        }
        let offset: usize = self.parts[..part].iter().map(|p| p.points.len()).sum();
        u32::try_from(offset + point).ok()
    }

    /// The inverse of [`DeviceInfo::led_index`]: `(part, point)` of a device LED index.
    pub fn led_position(&self, index: u32) -> Option<(usize, usize)> {
        let mut rest = index as usize;
        for (p, part) in self.parts.iter().enumerate() {
            if rest < part.points.len() {
                return Some((p, rest));
            }
            rest -= part.points.len();
        }
        None
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Inventory {
    pub revision: u64,
    pub devices: Vec<DeviceInfo>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum DeviceState {
    #[default]
    Starting,
    Active,
    Idle,
    /// Another program holds the device.
    Busy,
    Gone,
    /// The device did not identify as expected; left alone until the next rescan.
    Rejected,
    Disabled,
    Error,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceStatus {
    pub key: String,
    /// Model name, so devices that never opened (busy, rejected) still show a name.
    pub name: String,
    pub state: DeviceState,
    pub hz: f32,
    pub frames: u64,
    pub error: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureStatus {
    /// Off, Starting, Running, Recovering, Unavailable.
    pub state: String,
    pub fps: f32,
    pub resets: u64,
    pub display: usize,
    pub error: String,
    pub helper_ram_mb: f32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub pid: u32,
    pub version: String,
    pub timestamp_ms: u64,
    /// Control revision the engine is rendering.
    pub revision: u64,
    pub inventory_revision: u64,
    pub enabled: bool,
    pub devices: Vec<DeviceStatus>,
    pub capture: CaptureStatus,
    pub displays: Vec<String>,
    pub warnings: Vec<String>,
    /// Latest screen grid (only while the Screen effect is active).
    pub grid: Vec<Rgb>,
    /// Task Manager style CPU percentage of the engine process.
    pub cpu: f32,
    /// Why automation changed the lighting right now (empty: no override).
    pub override_reason: String,
    pub needs: NeedsMsg,
    pub audio: AudioStatus,
    pub ram_mb: f32,
    pub uptime_secs: u64,
}

#[cfg(test)]
mod color_order_tests {
    use super::*;

    #[test]
    fn each_order_puts_the_bytes_where_that_led_reads_them() {
        let c = [10, 20, 30];
        assert_eq!(ColorOrder::Rgb.encode(c), [10, 20, 30]);
        assert_eq!(ColorOrder::Grb.encode(c), [20, 10, 30]);
        assert_eq!(ColorOrder::Bgr.encode(c), [30, 20, 10]);
        // An LED reading G,R,B gets red and green back where they belong.
        let sent = ColorOrder::Grb.encode(c);
        assert_eq!([sent[1], sent[0], sent[2]], c);
        let all: std::collections::BTreeSet<Rgb> =
            ColorOrder::ALL.iter().map(|o| o.encode(c)).collect();
        assert_eq!(all.len(), 6);
    }

    #[test]
    fn only_the_chosen_part_is_reordered() {
        let part = |key: &str, n| PartInfo {
            key: key.into(),
            points: vec![[0.5, 0.5]; n],
            ..PartInfo::default()
        };
        let info = DeviceInfo {
            parts: vec![part("onboard", 2), part("argb1", 3)],
            ..DeviceInfo::default()
        };
        let mut settings = DeviceSettings::default();
        settings.color_order.insert("argb1".into(), ColorOrder::Bgr);
        let mut frame = vec![[1, 2, 3]; 5];
        apply_part_output(&info, &settings, &mut frame);
        assert_eq!(frame[..2], [[1, 2, 3]; 2]);
        assert_eq!(frame[2..], [[3, 2, 1]; 3]);
        let json = serde_json::to_string(&settings).unwrap();
        assert!(json.contains(r#""argb1":"bgr""#), "{json}");
    }

    #[test]
    fn asus_board_switch_defaults_on_and_is_written_only_when_off() {
        let cfg: Config = serde_json::from_str("{}").unwrap();
        assert!(cfg.asus_board_switch);
        assert!(
            !serde_json::to_string(&cfg)
                .unwrap()
                .contains("asus_board_switch")
        );
        let off = Config {
            asus_board_switch: false,
            ..Config::default()
        };
        let json = serde_json::to_string(&off).unwrap();
        assert!(json.contains(r#""asus_board_switch":false"#), "{json}");
        let back: Config = serde_json::from_str(&json).unwrap();
        assert!(!back.asus_board_switch);
    }

    #[test]
    fn saved_gradients_replace_by_name_and_are_checked() {
        use effect::{Paint, Stop};
        let stops = |n: usize| -> Vec<Stop> {
            (0..n)
                .map(|i| Stop {
                    at: i as f32 / n.max(2) as f32,
                    color: Paint::Rgb([i as u8, 0, 0]),
                })
                .collect()
        };
        let mut cfg = Config::default();
        assert!(!serde_json::to_string(&cfg).unwrap().contains("gradients"));
        cfg.save_gradient("  Lava ", &stops(3)).unwrap();
        cfg.save_gradient("lava", &stops(4)).unwrap();
        assert_eq!(cfg.gradients.len(), 1, "same name replaces");
        assert_eq!(cfg.gradients[0].stops.len(), 4);
        assert!(cfg.save_gradient("", &stops(2)).is_err());
        assert!(cfg.save_gradient("x", &stops(1)).is_err());
        assert!(cfg.save_gradient(&"n".repeat(33), &stops(2)).is_err());
        assert!(cfg.save_gradient("a\tb", &stops(2)).is_err());
        for i in 1..MAX_SAVED_GRADIENTS {
            cfg.save_gradient(&format!("g{i}"), &stops(2)).unwrap();
        }
        assert!(cfg.save_gradient("one more", &stops(2)).is_err());
        cfg.save_gradient("G1", &stops(5)).unwrap();
        cfg.validate_gradients().unwrap();
        let back: Config = serde_json::from_str(&serde_json::to_string(&cfg).unwrap()).unwrap();
        assert_eq!(back.gradients, cfg.gradients);
        cfg.gradients[0].stops.truncate(1);
        assert!(cfg.validate_gradients().is_err());
        cfg.gradients.clear();
        cfg.gradients.push(SavedGradient {
            name: "\u{7}".into(),
            stops: stops(2),
        });
        assert!(cfg.validate_gradients().is_err());
    }

    #[test]
    fn power_limit_dims_only_heavy_mixes_and_balance_tints_one_part() {
        let part = |key: &str, n| PartInfo {
            key: key.into(),
            points: vec![[0.5, 0.5]; n],
            ..PartInfo::default()
        };
        let info = DeviceInfo {
            parts: vec![part("argb2", 1), part("argb3", 2)],
            ..DeviceInfo::default()
        };
        let mut settings = DeviceSettings::default();
        settings.power_limit.insert("argb3".into(), 0.35);
        // A single primary is a third of full white: under the limit, untouched.
        let mut blue = vec![[0, 0, 255]; 3];
        apply_part_output(&info, &settings, &mut blue);
        assert_eq!(blue, vec![[0, 0, 255]; 3]);
        // Light blue (64 % of full white) is scaled to the limit; hue is kept.
        let mut light = vec![[56, 182, 255]; 3];
        apply_part_output(&info, &settings, &mut light);
        assert_eq!(light[0], [56, 182, 255], "other parts keep full power");
        let sum: u32 = light[1].iter().map(|&v| u32::from(v)).sum();
        assert!((265..=270).contains(&sum), "{:?}", light[1]);
        assert!(light[1][2] > light[1][1] && light[1][1] > light[1][0]);
        settings.power_limit.clear();
        settings
            .part_balance
            .insert("argb3".into(), [1.0, 0.5, 1.0]);
        let mut white = vec![[200, 200, 200]; 3];
        apply_part_output(&info, &settings, &mut white);
        assert_eq!(
            white,
            vec![[200, 200, 200], [200, 100, 200], [200, 100, 200]]
        );
    }
}
