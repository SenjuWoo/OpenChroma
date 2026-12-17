//! Desk geometry in canvas fractions: hit testing, clamping and snapping of parts.
//! Mirrors `chroma_core::map_point`, so what the user grabs is exactly where the LEDs are.

use chroma_core::{CANVAS_ASPECT, DeviceInfo, Placement, map_point};

pub const MIN_SCALE: f32 = 0.25;
pub const MAX_SCALE: f32 = 3.0;

/// Converts a canvas point (fractions) to part-local coordinates (0..1 inside the part).
pub fn to_local(place: Placement, extent: [f32; 2], [px, py]: [f32; 2]) -> [f32; 2] {
    // Work in isotropic units (canvas heights) so rotation keeps proportions.
    let dx = (px - place.x) * CANVAS_ASPECT;
    let dy = py - place.y;
    let (s, c) = place.rotation.to_radians().sin_cos();
    let x = c * dx + s * dy;
    let y = -s * dx + c * dy;
    let w = (extent[0] * place.scale * CANVAS_ASPECT).max(1e-6);
    let h = (extent[1] * place.scale).max(1e-6);
    [x / w + 0.5, y / h + 0.5]
}

/// Whether `point` lies on the part, with `pad` extra margin in canvas heights so thin
/// strips stay easy to grab.
pub fn hit(place: Placement, extent: [f32; 2], point: [f32; 2], pad: f32) -> bool {
    let [u, v] = to_local(place, extent, point);
    let pad_u = pad / (extent[0] * place.scale * CANVAS_ASPECT).max(1e-6);
    let pad_v = pad / (extent[1] * place.scale).max(1e-6);
    (-pad_u..=1.0 + pad_u).contains(&u) && (-pad_v..=1.0 + pad_v).contains(&v)
}

/// Half size of the rotated part's bounding box, as fractions of canvas width/height.
pub fn half_bounds(place: Placement, extent: [f32; 2]) -> [f32; 2] {
    let hw = extent[0] * place.scale * CANVAS_ASPECT / 2.0;
    let hh = extent[1] * place.scale / 2.0;
    let (s, c) = place.rotation.to_radians().sin_cos();
    [
        (c.abs() * hw + s.abs() * hh) / CANVAS_ASPECT,
        s.abs() * hw + c.abs() * hh,
    ]
}

pub fn normalize_degrees(deg: f32) -> f32 {
    let r = deg.rem_euclid(360.0);
    if r > 180.0 { r - 360.0 } else { r }
}

/// Keeps a part fully on the desk where possible and every value in the range the
/// engine accepts (`Scene::validate`).
pub fn clamp(place: Placement, extent: [f32; 2]) -> Placement {
    let scale = if place.scale.is_finite() {
        place.scale.clamp(MIN_SCALE, MAX_SCALE)
    } else {
        1.0
    };
    let rotation = if place.rotation.is_finite() {
        normalize_degrees(place.rotation)
    } else {
        0.0
    };
    let mut out = Placement {
        x: place.x,
        y: place.y,
        scale,
        rotation,
    };
    let [hx, hy] = half_bounds(out, extent);
    let fit = |v: f32, h: f32| {
        let v = if v.is_finite() { v } else { 0.5 };
        if h >= 0.5 { 0.5 } else { v.clamp(h, 1.0 - h) }
    };
    out.x = fit(out.x, hx).clamp(0.0, 1.0);
    out.y = fit(out.y, hy).clamp(0.0, 1.0);
    out
}

/// Snaps `value` to the nearest target within `threshold`. Returns the target used.
pub fn snap(value: f32, targets: &[f32], threshold: f32) -> (f32, Option<f32>) {
    let best = targets
        .iter()
        .copied()
        .filter(|t| (t - value).abs() <= threshold)
        .min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()));
    match best {
        Some(t) => (t, Some(t)),
        None => (value, None),
    }
}

/// Rounds an angle to the nearest multiple of `step` degrees.
pub fn snap_angle(deg: f32, step: f32) -> f32 {
    normalize_degrees((deg / step).round() * step)
}

/// The device LED nearest to canvas point `at` within `reach` canvas heights, as the
/// index [`DeviceInfo::led_index`] gives (what `led_colors` is keyed by). `place` gives
/// the placement of each part by index.
pub fn nearest_led(
    dev: &DeviceInfo,
    place: impl Fn(usize) -> Placement,
    at: [f32; 2],
    reach: f32,
) -> Option<u32> {
    let mut best = None;
    let mut best_d = reach * reach;
    for (p, part) in dev.parts.iter().enumerate() {
        let placement = place(p);
        for (i, &point) in part.points.iter().enumerate() {
            let [x, y] = map_point(placement, part.extent, point);
            let (dx, dy) = ((x - at[0]) * CANVAS_ASPECT, y - at[1]);
            let d = dx * dx + dy * dy;
            if d <= best_d {
                best_d = d;
                best = dev.led_index(p, i);
            }
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use chroma_core::map_point;

    fn at(x: f32, y: f32, scale: f32, rotation: f32) -> Placement {
        Placement {
            x,
            y,
            scale,
            rotation,
        }
    }

    #[test]
    fn to_local_inverts_map_point() {
        let extent = [0.46, 0.21];
        for rot in [0.0, 15.0, 90.0, -135.0] {
            let place = at(0.42, 0.6, 1.3, rot);
            for uv in [[0.0, 0.0], [1.0, 0.5], [0.25, 0.9]] {
                let p = map_point(place, extent, uv);
                let back = to_local(place, extent, p);
                assert!((back[0] - uv[0]).abs() < 1e-4 && (back[1] - uv[1]).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn hit_testing_respects_rotation_and_padding() {
        let extent = [0.4, 0.02];
        let flat = at(0.5, 0.5, 1.0, 0.0);
        assert!(hit(flat, extent, [0.65, 0.5], 0.0));
        assert!(!hit(flat, extent, [0.5, 0.53], 0.0));
        assert!(
            hit(flat, extent, [0.5, 0.53], 0.03),
            "padding grows thin strips"
        );
        let upright = at(0.5, 0.5, 1.0, 90.0);
        assert!(!hit(upright, extent, [0.65, 0.5], 0.0));
        assert!(hit(upright, extent, [0.5, 0.75], 0.0));
    }

    #[test]
    fn clamp_keeps_parts_on_the_desk() {
        let extent = [0.2, 0.2];
        let c = clamp(at(-0.3, 1.4, 9.0, 370.0), extent);
        assert_eq!(c.scale, MAX_SCALE);
        assert!((c.rotation - 10.0).abs() < 1e-4);
        let [hx, hy] = half_bounds(c, extent);
        assert!((c.x - hx).abs() < 1e-5 && (c.y - (1.0 - hy)).abs() < 1e-5);
        // Larger than the desk: centred.
        let big = clamp(at(-0.3, 1.4, 3.0, 10.0), [0.4, 0.4]);
        assert_eq!((big.x, big.y), (0.5, 0.5));
        let c = clamp(at(0.0, 1.0, 1.0, 0.0), extent);
        assert!((c.x - 0.1).abs() < 1e-5 && (c.y - 0.9).abs() < 1e-5);
        let c = clamp(at(f32::NAN, 0.5, f32::NAN, f32::INFINITY), extent);
        assert_eq!((c.x, c.scale, c.rotation), (0.5, 1.0, 0.0));
        let tiny = clamp(at(0.0, 0.0, 0.1, 0.0), [0.01, 0.01]);
        assert_eq!(tiny.scale, MIN_SCALE);
        assert!(tiny.x > 0.0 && tiny.y > 0.0);
    }

    #[test]
    fn nearest_led_gives_the_render_index_on_a_multi_part_device() {
        use chroma_core::{DeviceSettings, Effect, Frame, Scene};
        let inv = crate::demo::inventory();
        let board = &inv.devices[3];
        let place = |p: usize| board.parts[p].home;
        let argb2 = board.parts.iter().position(|p| p.key == "argb-2").unwrap();
        let part = &board.parts[argb2];
        // Onboard (2), two 12 V headers (1 each) and ARGB header 1 (30) come first.
        let offset = 2 + 1 + 1 + 30;
        let mut scene = Scene {
            effect: Effect::Solid,
            color: [5, 5, 5],
            brightness: 1.0,
            ..Scene::default()
        };
        let mut settings = DeviceSettings::default();
        for i in [0usize, 5, 17] {
            let at = map_point(place(argb2), part.extent, part.points[i]);
            let index = nearest_led(board, place, at, 0.01).unwrap();
            assert_eq!(index, board.led_index(argb2, i).unwrap());
            assert_eq!(index as usize, offset + i);
            settings.led_colors.insert(index, [200, i as u8, 0]);
        }
        scene.devices.insert(board.key.clone(), settings);
        let mut out = Vec::new();
        scene.render(board, &scene.program(), &Frame::at(0.0, 0), &mut out);
        for i in [0usize, 5, 17] {
            assert_eq!(out[offset + i], [200, i as u8, 0], "painted where clicked");
        }
        assert_eq!(out[offset + 1], [5, 5, 5]);
        assert_eq!(
            nearest_led(board, place, [0.0, 0.0], 0.01),
            None,
            "out of reach"
        );
    }

    #[test]
    fn snapping() {
        assert_eq!(snap(0.497, &[0.2, 0.5], 0.01), (0.5, Some(0.5)));
        assert_eq!(snap(0.47, &[0.2, 0.5], 0.01), (0.47, None));
        assert_eq!(snap_angle(22.0, 15.0), 15.0);
        assert_eq!(snap_angle(-176.0, 15.0), 180.0);
        assert_eq!(normalize_degrees(-190.0), 170.0);
    }
}
