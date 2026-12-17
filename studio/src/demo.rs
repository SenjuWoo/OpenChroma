//! Built-in demo data (`--demo`): the four devices of the reference PC, a plausible
//! engine status and a synthetic screen grid, so the studio can be shown and laid out
//! without an engine.

use crate::system::Conflict;
use chroma_core::{
    CaptureStatus, DeviceInfo, DeviceState, DeviceStatus, Effect, GRID_HEIGHT, GRID_WIDTH,
    Inventory, Kind, PartInfo, Placement, Rgb, Scene, Status,
};

fn home(x: f32, y: f32) -> Placement {
    Placement {
        x,
        y,
        scale: 1.0,
        rotation: 0.0,
    }
}

fn part(key: &str, name: &str, kind: Kind, extent: [f32; 2], at: Placement) -> PartInfo {
    PartInfo {
        key: key.into(),
        name: name.into(),
        kind,
        extent,
        home: at,
        spread: [0.06, 0.1],
        points: Vec::new(),
        adjustable: false,
    }
}

/// Evenly spaced LEDs along the long axis of a strip.
pub fn strip_points(count: usize) -> Vec<[f32; 2]> {
    (0..count)
        .map(|i| [(i as f32 + 0.5) / count as f32, 0.5])
        .collect()
}

/// Key centres of a full-size layout (109 keys on a 21 x 6 unit grid), in wire order.
pub fn keyboard_points() -> Vec<[f32; 2]> {
    const ROWS: [&[(f32, f32)]; 6] = [
        &[
            (0., 1.),
            (1.55, 1.),
            (2.55, 1.),
            (3.55, 1.),
            (4.55, 1.),
            (5.8, 1.),
            (6.8, 1.),
            (7.8, 1.),
            (8.8, 1.),
            (10., 1.),
            (11., 1.),
            (12., 1.),
            (13., 1.),
            (14.45, 1.),
            (15.45, 1.),
            (16.45, 1.),
            (19.1, 1.),
        ],
        &[
            (0., 1.),
            (1., 1.),
            (2., 1.),
            (3., 1.),
            (4., 1.),
            (5., 1.),
            (6., 1.),
            (7., 1.),
            (8., 1.),
            (9., 1.),
            (10., 1.),
            (11., 1.),
            (12., 1.),
            (13., 1.15),
            (14.45, 1.),
            (15.45, 1.),
            (16.45, 1.),
            (17.7, 1.),
            (18.7, 1.),
            (19.7, 1.),
            (20.7, 1.),
        ],
        &[
            (0., 1.4),
            (1.4, 1.),
            (2.4, 1.),
            (3.4, 1.),
            (4.4, 1.),
            (5.4, 1.),
            (6.4, 1.),
            (7.4, 1.),
            (8.4, 1.),
            (9.4, 1.),
            (10.4, 1.),
            (11.4, 1.),
            (12.4, 1.),
            (13.4, 0.75),
            (14.45, 1.),
            (15.45, 1.),
            (16.45, 1.),
            (17.7, 1.),
            (18.7, 1.),
            (19.7, 1.),
            (20.7, 1.),
        ],
        &[
            (0., 1.6),
            (1.6, 1.),
            (2.6, 1.),
            (3.6, 1.),
            (4.6, 1.),
            (5.6, 1.),
            (6.6, 1.),
            (7.6, 1.),
            (8.6, 1.),
            (9.6, 1.),
            (10.6, 1.),
            (11.6, 1.),
            (12.6, 0.55),
            (13.15, 1.),
            (17.7, 1.),
            (18.7, 1.),
            (19.7, 1.),
        ],
        &[
            (0., 1.2),
            (1.2, 0.75),
            (1.95, 1.),
            (2.95, 1.),
            (3.95, 1.),
            (4.95, 1.),
            (5.95, 1.),
            (6.95, 1.),
            (7.95, 1.),
            (8.95, 1.),
            (9.95, 1.),
            (10.95, 1.),
            (11.95, 2.2),
            (15.45, 1.),
            (17.7, 1.),
            (18.7, 1.),
            (19.7, 1.),
            (20.7, 1.),
        ],
        &[
            (0., 1.25),
            (1.25, 1.25),
            (2.5, 1.25),
            (3.75, 1.8),
            (5.55, 2.6),
            (8.15, 1.8),
            (9.95, 1.05),
            (11., 1.05),
            (12.05, 1.05),
            (13.1, 1.05),
            (14.45, 1.),
            (15.45, 1.),
            (16.45, 1.),
            (17.7, 2.),
            (19.7, 1.),
        ],
    ];
    let mut out = Vec::with_capacity(109);
    for (row, keys) in ROWS.iter().enumerate() {
        for &(x, w) in *keys {
            out.push([
                0.03 + (x + w / 2.0) / 21.7 * 0.94,
                0.13 + row as f32 * 0.148,
            ]);
        }
    }
    out
}

/// The devices of the reference PC with their default desk positions.
pub fn inventory() -> Inventory {
    let mut left = part(
        "left",
        "Left speaker",
        Kind::Speaker,
        [0.09, 0.26],
        home(0.115, 0.42),
    );
    left.points = vec![[0.5, 0.56], [0.5, 0.09]];
    left.spread = [0.08, 0.12];
    let mut right = left.clone();
    right.key = "right".into();
    right.name = "Right speaker".into();
    right.home = home(0.77, 0.42);

    let mut mouse = part(
        "body",
        "Mouse",
        Kind::Mouse,
        [0.075, 0.21],
        home(0.76, 0.79),
    );
    mouse.points = vec![
        [0.5, 0.19],
        [0.5, 0.66],
        [0.14, 0.24],
        [0.08, 0.4],
        [0.08, 0.56],
        [0.13, 0.74],
        [0.32, 0.92],
        [0.68, 0.92],
        [0.87, 0.74],
        [0.92, 0.5],
        [0.86, 0.26],
    ];
    mouse.spread = [0.04, 0.06];

    let mut keys = part(
        "keys",
        "Keys",
        Kind::Keyboard,
        [0.46, 0.21],
        home(0.42, 0.79),
    );
    keys.points = keyboard_points();
    keys.spread = [0.03, 0.05];

    let mut board = part(
        "onboard",
        "Onboard",
        Kind::Motherboard,
        [0.12, 0.45],
        home(0.91, 0.42),
    );
    board.points = vec![[0.18, 0.12], [0.7, 0.84]];
    let v12 = |key: &str, name: &str, y: f32| {
        let mut p = part(key, name, Kind::Strip, [0.11, 0.024], home(0.91, y));
        p.points = vec![[0.5, 0.5]];
        p
    };
    let header_1 = v12("12v-1", "12 V header 1", 0.73);
    let header_2 = v12("12v-2", "12 V header 2", 0.78);
    let argb = |key: &str, name: &str, at: Placement, extent: [f32; 2], leds: usize| {
        let mut p = part(key, name, Kind::Strip, extent, at);
        p.points = strip_points(leds);
        p.adjustable = true;
        p.spread = [0.03, 0.05];
        p
    };
    let argb_1 = argb(
        "argb-1",
        "ARGB header 1",
        home(0.455, 0.1),
        [0.56, 0.026],
        30,
    );
    let argb_2 = argb(
        "argb-2",
        "ARGB header 2",
        home(0.455, 0.585),
        [0.34, 0.026],
        18,
    );
    let argb_3 = argb(
        "argb-3",
        "ARGB header 3",
        home(0.91, 0.87),
        [0.11, 0.024],
        0,
    );

    let devices = vec![
        DeviceInfo {
            experimental: false,
            key: "g560-0".into(),
            model: "G560".into(),
            name: "Logitech G560".into(),
            vendor: "Logitech".into(),
            kind: Kind::Speaker,
            detail: "USB HID, interface 2".into(),
            parts: vec![left, right],
        },
        DeviceInfo {
            experimental: false,
            key: "basilisk-v3-0".into(),
            model: "Basilisk V3".into(),
            name: "Razer Basilisk V3".into(),
            vendor: "Razer".into(),
            kind: Kind::Mouse,
            detail: "USB HID, interface 3".into(),
            parts: vec![mouse],
        },
        DeviceInfo {
            experimental: false,
            key: "scope-ii-nx-0".into(),
            model: "Strix Scope II NX".into(),
            name: "ROG Strix Scope II NX".into(),
            vendor: "ASUS".into(),
            kind: Kind::Keyboard,
            detail: "USB HID, interface 1".into(),
            parts: vec![keys],
        },
        DeviceInfo {
            experimental: false,
            key: "aura-b850-f-0".into(),
            model: "Aura B850-F".into(),
            name: "ROG Strix B850-F".into(),
            vendor: "ASUS".into(),
            kind: Kind::Motherboard,
            detail: "Aura USB controller".into(),
            parts: vec![board, header_1, header_2, argb_1, argb_2, argb_3],
        },
    ];
    Inventory {
        revision: 1,
        devices,
    }
}

/// Extra demo devices (`--extra-devices`): a mouse driven by an experimental row and a
/// light bar found through the generic HID LampArray driver without a product name.
pub fn extra_devices() -> Vec<DeviceInfo> {
    let mut mouse = part(
        "mouse",
        "Mouse",
        Kind::Mouse,
        [0.075, 0.21],
        home(0.63, 0.36),
    );
    mouse.points = vec![[0.5, 0.19], [0.5, 0.66], [0.5, 0.9]];
    mouse.spread = [0.04, 0.06];
    let mut lamps = part(
        "lamps",
        "Lamps",
        Kind::Generic,
        [0.3, 0.05],
        home(0.42, 0.33),
    );
    lamps.points = strip_points(12);
    lamps.spread = [0.02, 0.05];
    vec![
        DeviceInfo {
            experimental: true,
            key: "razer-basilisk-v3-pro#1a2b".into(),
            model: "razer-basilisk-v3-pro".into(),
            name: "Razer Basilisk V3 Pro (wired)".into(),
            vendor: "Razer".into(),
            kind: Kind::Mouse,
            detail: "USB HID 1532:00AA".into(),
            parts: vec![mouse],
        },
        DeviceInfo {
            experimental: false,
            key: "lamparray-1234-5678#9c0d".into(),
            model: "lamparray-1234-5678".into(),
            name: "LampArray 1234:5678".into(),
            vendor: "HID LampArray".into(),
            kind: Kind::Generic,
            detail: "HID LampArray 1234:5678 · 12 lamps".into(),
            parts: vec![lamps],
        },
    ]
}

/// A plausible engine status for the demo, reflecting the current scene.
pub fn status(
    inventory: &Inventory,
    scene: &Scene,
    enabled: bool,
    uptime_secs: u64,
    grid: &[Rgb],
) -> Status {
    let animated = enabled
        && (scene.effect.animated()
            || ((scene.effect == Effect::Custom
                || !scene.overlays.is_empty()
                || scene.devices.values().any(|d| d.look.is_some()))
                && scene.programs().needs().clock));
    let devices = inventory
        .devices
        .iter()
        .map(|d| {
            let on = scene.devices.get(&d.key).is_none_or(|s| s.enabled);
            let (state, hz) = if !on {
                (DeviceState::Disabled, 0.0)
            } else if animated {
                let hz = match d.kind {
                    Kind::Speaker => 16.0,
                    Kind::Motherboard => 30.0,
                    _ => 60.0,
                };
                (DeviceState::Active, hz)
            } else {
                (DeviceState::Idle, 0.5)
            };
            DeviceStatus {
                key: d.key.clone(),
                name: d.name.clone(),
                state,
                hz,
                frames: uptime_secs * hz as u64,
                error: String::new(),
            }
        })
        .collect();
    let screen = enabled && scene.effect == Effect::Screen;
    Status {
        override_reason: String::new(),
        needs: Default::default(),
        audio: Default::default(),
        pid: 0,
        version: "demo".into(),
        timestamp_ms: chroma_core::now_ms(),
        revision: 0,
        inventory_revision: inventory.revision,
        enabled,
        devices,
        capture: CaptureStatus {
            state: if screen { "Running" } else { "Off" }.into(),
            fps: if screen { 60.0 } else { 0.0 },
            resets: 0,
            display: scene.display,
            error: String::new(),
            helper_ram_mb: if screen { 41.5 } else { 0.0 },
        },
        displays: vec![
            "ROG Strix XG27AQWMG".into(),
            "Display 2 (1920 x 1080)".into(),
        ],
        warnings: Vec::new(),
        grid: if screen { grid.to_vec() } else { Vec::new() },
        cpu: if animated { 0.4 } else { 0.0 },
        ram_mb: 13.6,
        uptime_secs,
    }
}

/// Synthetic full-screen picture for the Screen effect: a slowly moving sunset scene, so
/// every edge of the display has colour.
pub fn grid(t: f32, out: &mut Vec<Rgb>) {
    fn lerp(a: [f32; 3], b: [f32; 3], k: f32) -> [f32; 3] {
        let k = k.clamp(0.0, 1.0);
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
    }
    out.clear();
    let sun = (0.5 + 0.3 * (t * 0.12).sin(), 0.5);
    for y in 0..GRID_HEIGHT {
        for x in 0..GRID_WIDTH {
            let u = (x as f32 + 0.5) / GRID_WIDTH as f32;
            let v = (y as f32 + 0.5) / GRID_HEIGHT as f32;
            let horizon = 0.62;
            let mut c = if v < horizon {
                let sky = lerp([24.0, 36.0, 120.0], [214.0, 72.0, 150.0], v / horizon);
                lerp(sky, [70.0, 40.0, 160.0], 0.35 * (1.0 - u))
            } else {
                let k = (v - horizon) / (1.0 - horizon);
                let ground = lerp([18.0, 150.0, 140.0], [8.0, 40.0, 60.0], k);
                let lines = 0.5 + 0.5 * ((u - 0.5) / (v - 0.55) * 9.0 + t * 1.5).sin();
                lerp(ground, [60.0, 230.0, 210.0], 0.25 * lines * (1.0 - k))
            };
            let d = ((u - sun.0) * 1.6).powi(2) + (v - sun.1).powi(2);
            let glow = (-d * 14.0).exp();
            c = lerp(c, [255.0, 196.0, 96.0], glow);
            out.push(c.map(|v| v.clamp(0.0, 255.0) as u8));
        }
    }
}

/// Competing software as it is typically found on the reference PC.
pub const CONFLICTS: [Conflict; 3] = [
    Conflict {
        id: "lghub",
        name: "Logitech G HUB",
        affects: "G560 speakers",
        loses: "G HUB macros, DPI overlays and game profiles",
        running: 3,
        needs_admin: false,
        can_keep_off: false,
    },
    Conflict {
        id: "razer",
        name: "Razer Synapse",
        affects: "Basilisk V3 mouse",
        loses: "Synapse macros and button remaps (onboard DPI stays)",
        running: 4,
        needs_admin: false,
        can_keep_off: false,
    },
    Conflict {
        id: "armoury-lighting",
        name: "ASUS Lighting Service",
        affects: "Scope II keyboard and motherboard lighting",
        loses: "Aura Sync effects (fans and power are not touched)",
        running: 1,
        needs_admin: true,
        can_keep_off: true,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn led_counts_match_the_reference_hardware() {
        let inv = inventory();
        let counts: Vec<usize> = inv.devices.iter().map(DeviceInfo::led_count).collect();
        assert_eq!(counts, vec![4, 11, 109, 52]);
        let board = &inv.devices[3];
        assert_eq!(board.parts.len(), 6);
        assert_eq!(board.parts.iter().filter(|p| p.adjustable).count(), 3);
        assert_eq!(board.parts[1].points.len(), 1, "12 V headers have one zone");
    }

    #[test]
    fn points_homes_and_keys_are_valid() {
        let inv = inventory();
        let mut keys = std::collections::BTreeSet::new();
        let mut scene = Scene::default();
        for d in &inv.devices {
            for p in &d.parts {
                assert!(keys.insert(Scene::placement_key(&d.key, &p.key)));
                assert!(p.extent.iter().all(|&e| e > 0.0 && e <= 1.0));
                for pt in &p.points {
                    assert!(
                        pt.iter().all(|v| (0.0..=1.0).contains(v)),
                        "{}/{} point {pt:?}",
                        d.key,
                        p.key
                    );
                }
                scene
                    .placements
                    .insert(Scene::placement_key(&d.key, &p.key), p.home);
            }
        }
        assert!(scene.validate().is_ok());
    }

    #[test]
    fn demo_status_and_grid_shapes() {
        let inv = inventory();
        let mut cells = Vec::new();
        grid(1.0, &mut cells);
        assert_eq!(cells.len(), chroma_core::GRID_CELLS);
        let scene = Scene {
            effect: Effect::Screen,
            ..Scene::default()
        };
        let s = status(&inv, &scene, true, 5, &cells);
        assert_eq!(s.devices.len(), 4);
        assert_eq!(s.grid.len(), chroma_core::GRID_CELLS);
        assert_eq!(s.capture.state, "Running");
        let off = status(&inv, &Scene::default(), false, 5, &cells);
        assert!(off.devices.iter().all(|d| d.state == DeviceState::Idle));
    }
}
