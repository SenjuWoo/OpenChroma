//! Effect math and per-device frame rendering. Pure functions shared by engine and studio.

use crate::effect::{self, Frame, Led, Program};
use crate::{
    CANVAS_ASPECT, DeviceInfo, DeviceSettings, Effect, GRID_CELLS, GRID_HEIGHT, GRID_WIDTH, Kind,
    Placement, Rgb, Scene,
};

impl Default for Scene {
    fn default() -> Self {
        Self {
            effect: Effect::Wave,
            color: [49, 231, 205],
            accent: [196, 99, 255],
            brightness: 0.72,
            speed: 1.0,
            smoothing_ms: 85,
            display: 0,
            placements: Default::default(),
            devices: Default::default(),
            custom: None,
            custom_name: String::new(),
            overlays: Vec::new(),
        }
    }
}

/// Shared effect clock in seconds: wall-clock milliseconds since local-day start (UTC
/// day boundary). Engine and studio both use it so the preview animates in phase with
/// the hardware. It wraps once a day, which shows as a single small jump.
pub fn clock_secs() -> f32 {
    (crate::now_ms() % 86_400_000) as f32 / 1000.0
}

fn scale(color: Rgb, k: f32) -> Rgb {
    color.map(|v| (v as f32 * k.clamp(0.0, 1.0)).round() as u8)
}

/// Area-weighted average of a screen grid over `region` (`[x0, y0, x1, y1]` fractions).
/// Fractional weights avoid visible steps when a region moves across cell boundaries.
/// A missing or malformed grid yields black, never a stale image.
pub fn average(grid: &[Rgb], region: [f32; 4]) -> Rgb {
    if grid.len() != GRID_CELLS {
        return [0; 3];
    }
    let [x0, y0, x1, y1] = region.map(|v| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.0
        }
    });
    let (x0, y0) = (x0 * GRID_WIDTH as f32, y0 * GRID_HEIGHT as f32);
    let (x1, y1) = (x1 * GRID_WIDTH as f32, y1 * GRID_HEIGHT as f32);
    let mut sums = [0f32; 3];
    let mut weight = 0.0;
    for y in y0.floor() as usize..(y1.ceil() as usize).min(GRID_HEIGHT) {
        let dy = y1.min(y as f32 + 1.0) - y0.max(y as f32);
        for x in x0.floor() as usize..(x1.ceil() as usize).min(GRID_WIDTH) {
            let w = dy * (x1.min(x as f32 + 1.0) - x0.max(x as f32));
            if w <= 0.0 {
                continue;
            }
            let px = grid[y * GRID_WIDTH + x];
            weight += w;
            for i in 0..3 {
                sums[i] += px[i] as f32 * w;
            }
        }
    }
    if weight <= 0.0 {
        [0; 3]
    } else {
        sums.map(|v| (v / weight).round() as u8)
    }
}

/// Maps a part-local point (0..1) to canvas coordinates, honouring scale, rotation and
/// the canvas aspect ratio so rotation keeps physical proportions.
pub fn map_point(place: Placement, extent: [f32; 2], [u, v]: [f32; 2]) -> [f32; 2] {
    let x = (u - 0.5) * extent[0] * place.scale;
    let y = (v - 0.5) * extent[1] * place.scale;
    let (s, c) = place.rotation.to_radians().sin_cos();
    [
        place.x + c * x - s * y / CANVAS_ASPECT,
        place.y + s * x * CANVAS_ASPECT + c * y,
    ]
}

impl Scene {
    pub fn validate(&self) -> Result<(), String> {
        let finite = [self.brightness, self.speed].iter().all(|v| v.is_finite());
        if !finite
            || !(0.0..=1.0).contains(&self.brightness)
            || !(0.1..=4.0).contains(&self.speed)
            || self.smoothing_ms > 2000
        {
            return Err("Brightness, speed or smoothing is out of range".into());
        }
        for p in self.placements.values() {
            let ok = (0.0..=1.0).contains(&p.x)
                && (0.0..=1.0).contains(&p.y)
                && (0.25..=3.0).contains(&p.scale)
                && p.rotation.is_finite();
            if !ok {
                return Err("A device is placed outside the desk".into());
            }
        }
        for d in self.devices.values() {
            if !(0.0..=1.0).contains(&d.brightness) || d.strip_lengths.values().any(|&n| n > 300) {
                return Err("Device brightness or strip length is out of range".into());
            }
            let bad_region = d.screen_regions.values().any(|r| {
                r[0] >= r[2] || r[1] >= r[3] || r.iter().any(|v| !(0.0..=1.0).contains(v))
            });
            if bad_region {
                return Err("A screen region is empty or outside the display".into());
            }
            if d.led_colors.len() > 4096 {
                return Err("Too many painted LEDs".into());
            }
            if d.components.len() > 32 {
                return Err("Too many headers with fans or strips".into());
            }
            for chain in d.components.values() {
                crate::components::validate(chain)?;
            }
        }
        if let Some(custom) = &self.custom {
            custom.validate()?;
        }
        if self.overlays.len() > effect::MAX_OVERLAYS {
            return Err(format!(
                "At most {} layers can play on top",
                effect::MAX_OVERLAYS
            ));
        }
        for (i, layer) in self.overlays.iter().enumerate() {
            layer
                .validate()
                .map_err(|e| format!("On-top layer {}: {e}", i + 1))?;
        }
        if self.custom_name.chars().count() > 48 {
            return Err("The custom effect name is too long".into());
        }
        Ok(())
    }

    /// The effect resolved for rendering, colours bound, with the on-top layers drawn
    /// after the effect's own. Build it once per scene change. Off stays fully off.
    pub fn program(&self) -> Program {
        let def = match self.effect {
            Effect::Off => None,
            Effect::Custom => self.custom.clone(),
            e => effect::builtin(e),
        };
        def.map_or_else(Program::black, |mut d| {
            d.layers.extend(self.overlays.iter().cloned());
            Program::new(&d, self.color, self.accent, self.speed)
        })
    }

    pub fn placement_key(device: &str, part: &str) -> String {
        format!("{device}/{part}")
    }

    /// The user's placement of a part, looked up without allocating (render loops).
    pub fn placement(&self, device: &str, part: &str) -> Option<Placement> {
        thread_local!(static KEY: std::cell::RefCell<String> = const {
            std::cell::RefCell::new(String::new())
        });
        KEY.with_borrow_mut(|key| {
            key.clear();
            key.push_str(device);
            key.push('/');
            key.push_str(part);
            self.placements.get(key.as_str()).copied()
        })
    }

    /// Final colour at a canvas point with scene brightness applied. Convenience for
    /// one-off samples; render loops build the [`Program`] once and use [`Scene::shade`].
    pub fn sample(&self, x: f32, y: f32, time_secs: f32, grid: &[Rgb]) -> Rgb {
        let frame = Frame {
            grid,
            ..Frame::at(time_secs, crate::now_ms())
        };
        self.shade(&self.program(), x, y, &frame)
    }

    /// Brightness-scaled colour at a free canvas point (previews), using `program`.
    pub fn shade(&self, program: &Program, x: f32, y: f32, frame: &Frame) -> Rgb {
        scale(program.sample(&preview_led(x, y), frame), self.brightness)
    }

    pub fn device_settings(&self, key: &str) -> DeviceSettings {
        self.devices.get(key).cloned().unwrap_or_default()
    }

    /// Renders every LED of `device` in wire order into `out` (cleared first).
    pub fn render(
        &self,
        device: &DeviceInfo,
        program: &Program,
        frame: &Frame,
        out: &mut Vec<Rgb>,
    ) {
        out.clear();
        let settings = self.devices.get(&device.key);
        let enabled = settings.is_none_or(|s| s.enabled);
        if !enabled || self.effect == Effect::Off {
            out.resize(device.led_count(), [0; 3]);
            return;
        }
        let gain = self.brightness * settings.map_or(1.0, |s| s.brightness);
        let override_color = settings.and_then(|s| s.color_override);
        let regions = settings
            .filter(|_| self.effect == Effect::Screen)
            .map(|s| &s.screen_regions)
            .filter(|r| !r.is_empty());
        let mut index = 0u32;
        for part in &device.parts {
            let place = self.placement(&device.key, &part.key).unwrap_or(part.home);
            let kind = if part.kind == Kind::Generic {
                device.kind
            } else {
                part.kind
            };
            for &point in &part.points {
                let painted = settings.and_then(|s| s.led_colors.get(&index));
                let color = if let Some(&color) = painted {
                    color
                } else if let Some(color) = override_color {
                    color
                } else if let Some(&region) = regions.and_then(|r| r.get(&index)) {
                    average(frame.grid, region)
                } else {
                    let [x, y] = map_point(place, part.extent, point);
                    let led = Led {
                        x,
                        y,
                        seed: effect::led_seed(&device.key, index),
                        kind,
                        spread: part.spread,
                    };
                    program.sample(&led, frame)
                };
                out.push(scale(color, gain));
                index += 1;
            }
        }
    }
}

/// An LED at a free canvas point, for previews: the seed comes from the position so
/// sparkles stay put on the preview canvas.
pub fn preview_led(x: f32, y: f32) -> Led {
    let (qx, qy) = ((x * 4096.0) as i32 as u32, (y * 4096.0) as i32 as u32);
    Led {
        x,
        y,
        seed: effect::hash(qx ^ qy.rotate_left(13)),
        kind: Kind::Generic,
        spread: [0.041, 0.07],
    }
}

/// Exponential smoothing for Screen frames so LEDs fade instead of flickering.
#[derive(Default)]
pub struct Smoother {
    state: Vec<[f32; 3]>,
}

impl Smoother {
    /// Blends `frame` in place toward the new colours. `dt_ms` is the time since the
    /// previous call; `tau_ms` 0 disables smoothing.
    pub fn apply(&mut self, frame: &mut [Rgb], dt_ms: f32, tau_ms: u32) {
        if tau_ms == 0 || self.state.len() != frame.len() {
            self.state = frame.iter().map(|c| c.map(f32::from)).collect();
            return;
        }
        let k = 1.0 - (-dt_ms.max(0.0) / tau_ms as f32).exp();
        for (state, out) in self.state.iter_mut().zip(frame.iter_mut()) {
            for i in 0..3 {
                state[i] += (f32::from(out[i]) - state[i]) * k;
                out[i] = state[i].round() as u8;
            }
        }
    }

    pub fn reset(&mut self) {
        self.state.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Kind, PartInfo};

    fn device(points: Vec<[f32; 2]>) -> DeviceInfo {
        DeviceInfo {
            key: "speaker-0".into(),
            kind: Kind::Speaker,
            parts: vec![PartInfo {
                key: "left".into(),
                extent: [0.1, 0.2],
                home: Placement {
                    x: 0.25,
                    y: 0.5,
                    scale: 1.0,
                    rotation: 0.0,
                },
                spread: [0.1, 0.1],
                points,
                ..Default::default()
            }],
            ..Default::default()
        }
    }

    fn split_grid() -> Vec<Rgb> {
        (0..GRID_CELLS)
            .map(|i| {
                [
                    if i % GRID_WIDTH < 16 { 28 } else { 200 },
                    if i / GRID_WIDTH < 8 { 1 } else { 101 },
                    0,
                ]
            })
            .collect()
    }

    #[test]
    fn average_respects_partial_cell_coverage() {
        let mut grid = vec![[0; 3]; GRID_CELLS];
        grid[0] = [255; 3];
        assert_eq!(average(&grid, [0.0, 0.0, 1.5 / 32.0, 1.0 / 18.0]), [170; 3]);
        assert_eq!(average(&[], [0.0; 4]), [0; 3]);
        assert_eq!(average(&grid, [f32::NAN, 0.0, 1.0, 1.0])[0], 0);
    }

    #[test]
    fn rotation_considers_aspect_ratio() {
        let place = Placement {
            x: 0.5,
            y: 0.5,
            scale: 1.0,
            rotation: 90.0,
        };
        let [x, y] = map_point(place, [0.46, 0.21], [1.0, 0.5]);
        assert!((x - 0.5).abs() < 0.001);
        assert!((y - 0.90889).abs() < 0.001);
    }

    #[test]
    fn screen_regions_override_spatial_sampling() {
        let mut scene = Scene {
            effect: Effect::Screen,
            brightness: 1.0,
            ..Scene::default()
        };
        let dev = device(vec![[0.5, 0.5], [0.5, 0.5]]);
        let mut settings = DeviceSettings::default();
        settings.screen_regions.insert(1, [0.5, 0.5, 1.0, 1.0]);
        scene.devices.insert(dev.key.clone(), settings);
        let mut out = Vec::new();
        let grid = split_grid();
        let frame = Frame {
            grid: &grid,
            ..Frame::at(0.0, 0)
        };
        scene.render(&dev, &scene.program(), &frame, &mut out);
        assert_eq!(
            out[0][0], 28,
            "LED 0 samples the left half via its placement"
        );
        assert_eq!(out[1], [200, 101, 0], "LED 1 uses its explicit region");
    }

    #[test]
    fn disabled_off_and_override_rules() {
        let dev = device(vec![[0.0, 0.0], [1.0, 1.0]]);
        let mut scene = Scene {
            effect: Effect::Solid,
            brightness: 1.0,
            ..Scene::default()
        };
        let mut out = Vec::new();
        scene.devices.insert(
            dev.key.clone(),
            DeviceSettings {
                color_override: Some([9, 8, 7]),
                brightness: 0.5,
                ..Default::default()
            },
        );
        scene.render(&dev, &scene.program(), &Frame::at(0.0, 0), &mut out);
        assert_eq!(out, vec![[5, 4, 4]; 2]);
        scene.effect = Effect::Off;
        scene.render(&dev, &scene.program(), &Frame::at(0.0, 0), &mut out);
        assert_eq!(out, vec![[0; 3]; 2], "Off beats overrides");
        scene.effect = Effect::Solid;
        scene.devices.get_mut(&dev.key).unwrap().enabled = false;
        scene.render(&dev, &scene.program(), &Frame::at(0.0, 0), &mut out);
        assert_eq!(out, vec![[0; 3]; 2]);
    }

    #[test]
    fn painted_led_beats_effect_but_not_off() {
        let dev = device(vec![[0.0, 0.0], [1.0, 1.0]]);
        let mut scene = Scene {
            effect: Effect::Solid,
            color: [10, 10, 10],
            brightness: 1.0,
            ..Scene::default()
        };
        let mut settings = DeviceSettings::default();
        settings.led_colors.insert(1, [200, 0, 0]);
        scene.devices.insert(dev.key.clone(), settings);
        let mut out = Vec::new();
        scene.render(&dev, &scene.program(), &Frame::at(0.0, 0), &mut out);
        assert_eq!(out, vec![[10, 10, 10], [200, 0, 0]]);
        scene.effect = Effect::Off;
        scene.render(&dev, &scene.program(), &Frame::at(0.0, 0), &mut out);
        assert_eq!(out, vec![[0; 3]; 2]);
    }

    #[test]
    fn led_index_matches_render_order_across_parts() {
        let mut dev = device(vec![[0.1, 0.5], [0.9, 0.5]]);
        let mut middle = dev.parts[0].clone();
        middle.key = "middle".into();
        middle.points = vec![[0.5, 0.2], [0.5, 0.5], [0.5, 0.8]];
        let mut last = dev.parts[0].clone();
        last.key = "right".into();
        last.points = vec![[0.5, 0.5]];
        dev.parts.extend([middle, last]);
        assert_eq!(dev.led_index(0, 1), Some(1));
        assert_eq!(dev.led_index(1, 0), Some(2));
        assert_eq!(dev.led_index(2, 0), Some(5));
        assert_eq!(dev.led_index(1, 3), None, "past the part");
        assert_eq!(dev.led_index(3, 0), None, "no such part");
        let scene = Scene {
            effect: Effect::Solid,
            color: [1, 1, 1],
            brightness: 1.0,
            ..Scene::default()
        };
        // Paint every LED its own colour by (part, point); render must put each colour
        // at the index `led_index` gives, and `led_position` must invert it.
        let mut painted = scene.clone();
        let mut settings = DeviceSettings::default();
        for (p, part) in dev.parts.iter().enumerate() {
            for i in 0..part.points.len() {
                let index = dev.led_index(p, i).unwrap();
                assert_eq!(dev.led_position(index), Some((p, i)));
                settings
                    .led_colors
                    .insert(index, [p as u8 * 10, i as u8, 7]);
            }
        }
        assert_eq!(dev.led_position(dev.led_count() as u32), None);
        painted.devices.insert(dev.key.clone(), settings);
        let mut out = Vec::new();
        painted.render(&dev, &painted.program(), &Frame::at(0.0, 0), &mut out);
        let expected: Vec<Rgb> = vec![
            [0, 0, 7],
            [0, 1, 7],
            [10, 0, 7],
            [10, 1, 7],
            [10, 2, 7],
            [20, 0, 7],
        ];
        assert_eq!(out, expected);
    }

    #[test]
    fn override_keeps_layout_from_control() {
        let mut user = Scene::default();
        user.placements
            .insert("kb/keys".into(), Placement::default());
        user.devices.insert("kb".into(), DeviceSettings::default());
        user.brightness = 0.8;
        user.overlays = vec![solid([9, 9, 9], effect::Blend::Add)];
        let ripple = effect::builtin(Effect::Ripple)
            .unwrap()
            .layers
            .into_iter()
            .find(|l| matches!(l.source, effect::Source::Ripple { .. }))
            .unwrap();
        let look = Scene {
            effect: Effect::Spectrum,
            brightness: 0.5,
            overlays: vec![ripple],
            ..Scene::default()
        };
        let o = crate::Override {
            look: Some(look.clone()),
            dim: Some(0.5),
            ..Default::default()
        };
        let (s, on) = o.compose(&user, true);
        assert!(on);
        assert_eq!(s.effect, Effect::Spectrum);
        assert_eq!(
            s.overlays, look.overlays,
            "the look's on-top layers, not the user's"
        );
        assert!(
            s.program().needs().keys,
            "an on-top ripple in a look starts key input"
        );
        assert_eq!(s.placements, user.placements);
        assert_eq!(s.devices, user.devices);
        assert!((s.brightness - 0.25).abs() < 1e-6);
    }

    #[test]
    fn override_enabled_is_and() {
        let off = crate::Override {
            enabled: Some(false),
            ..Default::default()
        };
        let scene = Scene::default();
        assert!(!off.compose(&scene, true).1);
        assert!(!crate::Override::default().compose(&scene, false).1);
        assert!(crate::Override::default().compose(&scene, true).1);
        assert!(!crate::Override::default().is_active());
    }

    #[test]
    fn render_allocates_nothing() {
        let dev = device((0..64).map(|i| [i as f32 / 64.0, 0.5]).collect());
        let scene = Scene {
            effect: Effect::Starlight,
            ..Scene::default()
        };
        let program = scene.program();
        let mut out = Vec::with_capacity(64);
        scene.render(&dev, &program, &Frame::at(1.0, 0), &mut out);
        let before = crate::test_alloc::count();
        scene.render(&dev, &program, &Frame::at(2.0, 0), &mut out);
        assert_eq!(crate::test_alloc::count(), before);
    }

    #[test]
    fn validation_rejects_bad_regions_and_ranges() {
        let mut scene = Scene::default();
        assert!(scene.validate().is_ok());
        let mut s = DeviceSettings::default();
        s.screen_regions.insert(0, [0.5, 0.0, 0.25, 1.0]);
        scene.devices.insert("x".into(), s);
        assert!(scene.validate().is_err());
        let scene = Scene {
            speed: f32::NAN,
            ..Scene::default()
        };
        assert!(scene.validate().is_err());
    }

    #[test]
    fn smoother_converges_and_resets_on_resize() {
        let mut smoother = Smoother::default();
        let mut frame = vec![[0u8; 3]];
        smoother.apply(&mut frame, 16.0, 100);
        let mut frame = vec![[255u8; 3]];
        smoother.apply(&mut frame, 16.0, 100);
        assert!(frame[0][0] > 20 && frame[0][0] < 60);
        for _ in 0..100 {
            frame[0] = [255; 3];
            smoother.apply(&mut frame, 16.0, 100);
        }
        assert_eq!(frame[0], [255; 3]);
        let mut two = vec![[1u8; 3]; 2];
        smoother.apply(&mut two, 16.0, 100);
        assert_eq!(two, vec![[1; 3]; 2]);
    }

    #[test]
    fn animated_effects_change_over_time() {
        for effect in Effect::ALL {
            let scene = Scene {
                effect,
                ..Scene::default()
            };
            let moved = (0..16).any(|i| {
                let (x, y) = (i as f32 / 16.0, 0.4);
                scene.sample(x, y, 0.0, &[]) != scene.sample(x, y, 1.7, &[])
            });
            if effect.animated() && !matches!(effect, Effect::Screen | Effect::Ripple) {
                assert!(moved, "{effect:?} should animate");
            } else {
                assert!(!moved, "{effect:?} should be static");
            }
        }
    }

    /// Pins the exact 0.2.0 output of the seven original effects (captured before the
    /// layer-stack refactor). Any change here changes what users already see.
    #[test]
    fn legacy_effects_golden() {
        let grid: Vec<Rgb> = (0..GRID_CELLS)
            .map(|i| {
                [
                    (i * 7 % 256) as u8,
                    (i * 13 % 256) as u8,
                    (i * 29 % 256) as u8,
                ]
            })
            .collect();
        let points = [
            (0.1f32, 0.2f32, 3.0f32),
            (0.5, 0.5, 1234.567),
            (0.93, 0.81, 51_000.25),
            (0.33, 0.07, 86_000.9),
        ];
        let golden: [(Effect, [Rgb; 4]); 7] = [
            (
                Effect::Solid,
                [[160, 32, 72], [160, 32, 72], [160, 32, 72], [160, 32, 72]],
            ),
            (
                Effect::Breath,
                [[159, 32, 71], [92, 18, 42], [150, 30, 68], [66, 13, 30]],
            ),
            (
                Effect::Wave,
                [[78, 92, 141], [47, 115, 167], [95, 80, 126], [158, 33, 74]],
            ),
            (
                Effect::Spectrum,
                [[74, 24, 204], [204, 24, 87], [121, 24, 204], [204, 161, 24]],
            ),
            (
                Effect::Aurora,
                [[54, 60, 92], [106, 31, 61], [10, 142, 198], [94, 36, 66]],
            ),
            (
                Effect::Screen,
                [[142, 101, 105], [74, 104, 108], [77, 111, 93], [48, 85, 90]],
            ),
            (Effect::Off, [[0, 0, 0], [0, 0, 0], [0, 0, 0], [0, 0, 0]]),
        ];
        for (effect, expected) in golden {
            let scene = Scene {
                effect,
                color: [200, 40, 90],
                accent: [10, 180, 250],
                brightness: 0.8,
                speed: 1.3,
                ..Scene::default()
            };
            let got: Vec<Rgb> = points
                .iter()
                .map(|&(x, y, t)| scene.sample(x, y, t, &grid))
                .collect();
            assert_eq!(got, expected, "{effect:?}");
        }
    }

    #[test]
    fn custom_scene_renders_and_validates() {
        let mut scene = Scene {
            effect: Effect::Custom,
            brightness: 1.0,
            ..Scene::default()
        };
        assert_eq!(scene.sample(0.5, 0.5, 1.0, &[]), [0; 3], "no custom: black");
        scene.custom = effect::builtin(Effect::Solid);
        scene.color = [1, 2, 3];
        assert_eq!(scene.sample(0.5, 0.5, 1.0, &[]), [1, 2, 3]);
        scene.custom.as_mut().unwrap().layers[0].opacity = 7.0;
        assert!(scene.validate().is_err());
        let json = serde_json::to_string(&Scene::default()).unwrap();
        assert!(!json.contains("custom"), "old configs stay byte-compatible");
    }

    fn solid(color: Rgb, blend: effect::Blend) -> effect::Layer {
        effect::Layer {
            source: effect::Source::Solid {
                color: effect::Paint::Rgb(color),
            },
            blend,
            opacity: 1.0,
            drive: None,
            kinds: Vec::new(),
        }
    }

    #[test]
    fn overlays_draw_on_top_of_any_effect() {
        let mut scene = Scene {
            effect: Effect::Solid,
            color: [200, 0, 0],
            brightness: 1.0,
            ..Scene::default()
        };
        scene.overlays.push(solid([0, 0, 90], effect::Blend::Add));
        assert_eq!(scene.sample(0.5, 0.5, 1.0, &[]), [200, 0, 90]);
        scene
            .overlays
            .push(solid([0, 50, 0], effect::Blend::Normal));
        assert_eq!(
            scene.sample(0.5, 0.5, 1.0, &[]),
            [0, 50, 0],
            "drawn in order"
        );
        scene.effect = Effect::Off;
        assert_eq!(scene.sample(0.5, 0.5, 1.0, &[]), [0; 3], "Off stays off");
        assert!(scene.validate().is_ok());
    }

    #[test]
    fn overlays_fill_a_full_custom_stack_and_raise_needs() {
        let mut def = effect::builtin(Effect::Solid).unwrap();
        def.layers = vec![solid([10, 0, 0], effect::Blend::Normal); effect::MAX_LAYERS];
        let mut scene = Scene {
            effect: Effect::Custom,
            custom: Some(def),
            brightness: 1.0,
            ..Scene::default()
        };
        let ripple = effect::builtin(Effect::Ripple)
            .unwrap()
            .layers
            .into_iter()
            .find(|l| matches!(l.source, effect::Source::Ripple { .. }))
            .unwrap();
        assert!(!scene.program().needs().keys);
        scene.overlays = vec![solid([0, 0, 7], effect::Blend::Add); effect::MAX_OVERLAYS - 1];
        scene.overlays.push(ripple);
        assert!(scene.validate().is_ok());
        assert!(
            scene.program().needs().keys,
            "an on-top ripple listens to keys"
        );
        scene.overlays.truncate(1);
        assert_eq!(
            scene.sample(0.5, 0.5, 1.0, &[]),
            [10, 0, 7],
            "8 + overlays render"
        );
    }

    #[test]
    fn overlays_are_validated_and_stay_out_of_old_configs() {
        let mut scene = Scene::default();
        let json = serde_json::to_string(&scene).unwrap();
        assert!(!json.contains("overlays"));
        scene.overlays = vec![solid([1, 1, 1], effect::Blend::Add); effect::MAX_OVERLAYS + 1];
        assert!(scene.validate().is_err(), "too many");
        scene.overlays.truncate(1);
        scene.overlays[0].opacity = 2.0;
        assert!(scene.validate().is_err(), "out of range");
        scene.overlays[0].opacity = 0.5;
        let back: Scene = serde_json::from_str(&serde_json::to_string(&scene).unwrap()).unwrap();
        assert_eq!(back.overlays, scene.overlays);
    }
}
