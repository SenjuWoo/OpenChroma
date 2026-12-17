//! Key positions for reactive effects (ADR-019): a scan code maps to a point on a
//! standard full-size keyboard outline, which the engine places on the canvas where the
//! user's keyboard is. Only positions travel; characters and virtual keys never do.

use crate::{DeviceInfo, Kind, Placement, Scene, map_point};

/// Outline size in key units (full-size ANSI with numpad).
const WIDTH: f32 = 23.0;
const HEIGHT: f32 = 6.5;

/// Position (0..1 of the outline) of the key with this set-1 make code. `extended` is
/// the E0 prefix (Raw Input's `RI_KEY_E0`).
pub fn position(make_code: u16, extended: bool) -> Option<[f32; 2]> {
    let (x, row) = if extended {
        match make_code {
            0x37 => (16.25, 0.0),  // Print Screen
            0x52 => (16.25, 1.0),  // Insert
            0x47 => (17.25, 1.0),  // Home
            0x49 => (18.25, 1.0),  // Page Up
            0x35 => (20.5, 1.0),   // Numpad /
            0x53 => (16.25, 2.0),  // Delete
            0x4F => (17.25, 2.0),  // End
            0x51 => (18.25, 2.0),  // Page Down
            0x48 => (17.25, 4.0),  // Up
            0x1C => (22.5, 4.5),   // Numpad Enter
            0x5B => (1.875, 5.0),  // Left Windows
            0x38 => (10.625, 5.0), // Right Alt
            0x5C => (11.875, 5.0), // Right Windows
            0x5D => (13.125, 5.0), // Menu
            0x1D => (14.375, 5.0), // Right Ctrl
            0x4B => (16.25, 5.0),  // Left
            0x50 => (17.25, 5.0),  // Down
            0x4D => (18.25, 5.0),  // Right
            _ => return None,
        }
    } else {
        match make_code {
            0x01 => (0.5, 0.0),
            0x3B..=0x3E => (2.5 + f32::from(make_code - 0x3B), 0.0),
            0x3F..=0x42 => (7.0 + f32::from(make_code - 0x3F), 0.0),
            0x43 | 0x44 => (11.5 + f32::from(make_code - 0x43), 0.0),
            0x57 | 0x58 => (13.5 + f32::from(make_code - 0x57), 0.0),
            0x46 => (17.25, 0.0), // Scroll Lock
            0x29 => (0.5, 1.0),
            0x02..=0x0D => (1.5 + f32::from(make_code - 0x02), 1.0),
            0x0E => (14.0, 1.0),
            0x45 => (19.5, 1.0), // Num Lock
            0x37 => (21.5, 1.0), // Numpad *
            0x4A => (22.5, 1.0), // Numpad -
            0x0F => (0.75, 2.0),
            0x10..=0x1B => (2.0 + f32::from(make_code - 0x10), 2.0),
            0x2B => (14.25, 2.0),
            0x47..=0x49 => (19.5 + f32::from(make_code - 0x47), 2.0),
            0x4E => (22.5, 2.5), // Numpad +
            0x3A => (0.875, 3.0),
            0x1E..=0x28 => (2.25 + f32::from(make_code - 0x1E), 3.0),
            0x1C => (13.875, 3.0),
            0x4B..=0x4D => (19.5 + f32::from(make_code - 0x4B), 3.0),
            0x2A => (1.125, 4.0),
            0x2C..=0x35 => (2.75 + f32::from(make_code - 0x2C), 4.0),
            0x36 => (13.875, 4.0),
            0x4F..=0x51 => (19.5 + f32::from(make_code - 0x4F), 4.0),
            0x1D => (0.625, 5.0),
            0x38 => (3.125, 5.0),
            0x39 => (6.875, 5.0),
            0x52 => (20.0, 5.0),
            0x53 => (21.5, 5.0),
            _ => return None,
        }
    };
    let y = if row == 0.0 { 0.5 } else { row + 1.0 };
    Some([x / WIDTH, y / HEIGHT])
}

/// Where the keyboard outline sits on the canvas when no keyboard is connected.
const FALLBACK: (Placement, [f32; 2]) = (
    Placement {
        x: 0.5,
        y: 0.78,
        scale: 1.0,
        rotation: 0.0,
    },
    [0.46, 0.21],
);

/// Canvas point for an outline position: through the placement of the first keyboard
/// part, else the default outline at the bottom centre. Clamped to the canvas.
pub fn to_canvas(devices: &[DeviceInfo], scene: &Scene, pos: [f32; 2]) -> [f32; 2] {
    let (place, extent) = devices
        .iter()
        .filter(|d| d.kind == Kind::Keyboard)
        .find_map(|d| {
            let part = d.parts.first()?;
            let place = scene
                .placements
                .get(&Scene::placement_key(&d.key, &part.key))
                .copied()
                .unwrap_or(part.home);
            Some((place, part.extent))
        })
        .unwrap_or(FALLBACK);
    let p = pos.map(|v| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            0.5
        }
    });
    map_point(place, extent, p).map(|v| v.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_mapped_scan_code_is_inside_the_outline() {
        let mut seen = std::collections::BTreeSet::new();
        let mut count = 0;
        for ext in [false, true] {
            for code in 0..0x80u16 {
                if let Some([x, y]) = position(code, ext) {
                    assert!((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y));
                    assert!(seen.insert(((x * 1000.0) as u32, (y * 1000.0) as u32)));
                    count += 1;
                }
            }
        }
        assert!(count >= 100, "{count} keys mapped");
        let q = position(0x10, false).unwrap();
        let p = position(0x19, false).unwrap();
        assert!(
            q[0] < p[0] && (q[1] - p[1]).abs() < 1e-6,
            "Q left of P on one row"
        );
        let esc = position(0x01, false).unwrap();
        let space = position(0x39, false).unwrap();
        assert!(esc[1] < space[1], "Esc above Space");
    }

    #[test]
    fn canvas_mapping_follows_the_keyboard_or_falls_back() {
        let scene = Scene::default();
        let centre = to_canvas(&[], &scene, [0.5, 0.5]);
        assert!((centre[0] - 0.5).abs() < 1e-4 && (centre[1] - 0.78).abs() < 1e-4);
        let left = to_canvas(&[], &scene, [0.0, 0.5]);
        assert!(left[0] < centre[0]);
        let wild = to_canvas(&[], &scene, [f32::NAN, 9.0]);
        assert!(wild.iter().all(|v| (0.0..=1.0).contains(v)));
    }
}

// Win32 RegisterHotKey modifier bits (stable ABI values).
pub const MOD_ALT: u32 = 0x1;
pub const MOD_CONTROL: u32 = 0x2;
pub const MOD_SHIFT: u32 = 0x4;
pub const MOD_WIN: u32 = 0x8;
pub const MOD_NOREPEAT: u32 = 0x4000;

/// Hotkey text ("Ctrl+Alt+L") to RegisterHotKey modifiers and virtual key (ADR-025).
/// Returns `(modifiers, virtual key)`, or `None` for empty or unknown text. At least one
/// modifier is required so a bare letter never stops working as a letter.
pub fn hotkey(text: &str) -> Option<(u32, u32)> {
    let mut mods = 0;
    let mut key = None;
    for part in text.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "windows" => mods |= MOD_WIN,
            other => {
                if key.is_some() {
                    return None;
                }
                key = Some(vk(other)?);
            }
        }
    }
    if mods == 0 {
        return None;
    }
    Some((mods | MOD_NOREPEAT, key?))
}

fn vk(name: &str) -> Option<u32> {
    let bytes = name.as_bytes();
    if bytes.len() == 1 && (bytes[0].is_ascii_alphanumeric()) {
        return Some(u32::from(bytes[0].to_ascii_uppercase()));
    }
    if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0x70 + n - 1);
    }
    Some(match name {
        "space" => 0x20,
        "pageup" | "pgup" => 0x21,
        "pagedown" | "pgdn" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "insert" | "ins" => 0x2D,
        "delete" | "del" => 0x2E,
        "plus" | "=" => 0xBB,
        "minus" | "-" => 0xBD,
        "numplus" => 0x6B,
        "numminus" => 0x6D,
        "pause" => 0x13,
        "scrolllock" => 0x91,
        _ => return None,
    })
}

#[cfg(test)]
mod hotkey_tests {
    use super::*;

    #[test]
    fn hotkey_text_parses_common_bindings() {
        assert_eq!(
            hotkey("Ctrl+Alt+L"),
            Some((MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, u32::from(b'L')))
        );
        assert_eq!(hotkey("win + f12"), Some((MOD_WIN | MOD_NOREPEAT, 0x7B)));
        assert_eq!(hotkey("Ctrl+Shift+Up").map(|p| p.1), Some(0x26));
        assert_eq!(hotkey("Ctrl+Plus").map(|p| p.1), Some(0xBB));
        assert_eq!(hotkey("L"), None, "a modifier is required");
        assert_eq!(hotkey(""), None);
        assert_eq!(hotkey("Ctrl+A+B"), None);
        assert_eq!(hotkey("Ctrl+Nope"), None);
        assert_eq!(hotkey("Ctrl+F25"), None);
    }
}
