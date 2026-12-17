//! The brand ring, drawn procedurally so the studio window and the tray icon share it
//! without image files.

use std::f32::consts::TAU;

const STOPS: [[f32; 3]; 4] = [
    [64.0, 214.0, 193.0],
    [137.0, 125.0, 241.0],
    [244.0, 126.0, 121.0],
    [64.0, 214.0, 193.0],
];

/// Ring gradient at `t` (0..1, cyclic).
pub fn ring_rgb(t: f32) -> [u8; 3] {
    let t = t.rem_euclid(1.0) * 3.0;
    let i = (t.floor() as usize).min(2);
    let k = t - i as f32;
    let k = k * k * (3.0 - 2.0 * k);
    std::array::from_fn(|j| (STOPS[i][j] + (STOPS[i + 1][j] - STOPS[i][j]) * k) as u8)
}

/// How the icon is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// Full colour ring.
    On,
    /// Lighting off: the ring in grey.
    Off,
    /// Engine not running: grey ring with a gap.
    Offline,
}

/// Icon pixels: a soft gradient ring (RGBA, unmultiplied, row-major, top row first).
pub fn icon_rgba(size: u32) -> Vec<u8> {
    icon_rgba_look(size, Look::On)
}

pub fn icon_rgba_look(size: u32, look: Look) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let c = size as f32 / 2.0;
    let (inner, outer) = (0.50 * c, 0.90 * c);
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - c;
            let dy = y as f32 + 0.5 - c;
            let r = (dx * dx + dy * dy).sqrt();
            let mut coverage =
                (r - inner + 0.5).clamp(0.0, 1.0) * (outer - r + 0.5).clamp(0.0, 1.0);
            let t = (dy.atan2(dx) / TAU + 0.25).rem_euclid(1.0);
            if look == Look::Offline && !(0.08..=0.92).contains(&t) {
                coverage = 0.0;
            }
            let mut col = ring_rgb(t);
            if look != Look::On {
                let grey =
                    (col[0] as f32 * 0.3 + col[1] as f32 * 0.59 + col[2] as f32 * 0.11) * 0.8;
                col = [grey as u8; 3];
            }
            let core = (1.0 - r / inner).clamp(0.0, 1.0).powi(2) * 0.35;
            let (a, glow) = if coverage > 0.0 {
                (coverage, 0.0)
            } else if look == Look::On {
                (core, 1.0)
            } else {
                (0.0, 0.0)
            };
            let px: [u8; 3] = std::array::from_fn(|i| {
                (col[i] as f32 + (255.0 - col[i] as f32) * glow * 0.2) as u8
            });
            out.extend_from_slice(&[px[0], px[1], px[2], (a * 255.0) as u8]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_is_a_ring_with_transparent_corners() {
        let px = icon_rgba(64);
        assert_eq!(px.len(), 64 * 64 * 4);
        assert_eq!(px[3], 0, "corner is transparent");
        let ring = ((32 * 64) + 4 + 32 - 28 + 2) * 4;
        assert!(px[ring + 3] > 200);
        let off = icon_rgba_look(64, Look::Off);
        assert_eq!(off[ring], off[ring + 1], "grey when off");
        assert_ne!(
            icon_rgba_look(16, Look::Offline),
            icon_rgba_look(16, Look::Off)
        );
    }

    #[test]
    fn ring_gradient_is_cyclic() {
        assert_eq!(ring_rgb(0.0), ring_rgb(1.0));
    }
}
