//! What is plugged into an adjustable header: fans and strips, daisy-chained in wire
//! order. The chain sets the header's LED count and how its LEDs sit on the desk, so
//! a fan shows as a ring and effects sweep around it like on the real thing.

use crate::{CANVAS_ASPECT, DeviceSettings};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ComponentShape {
    /// LEDs in a ring, first LED at the top, clockwise.
    Fan,
    /// LEDs in a line, left to right.
    Strip,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    pub shape: ComponentShape,
    pub leds: u16,
}

pub const MAX_COMPONENTS: usize = 16;
pub const MAX_COMPONENT_LEDS: u16 = 120;

/// Common parts, offered when adding to a header. Any count can be typed too.
pub const PRESETS: [(&str, ComponentShape, u16); 12] = [
    ("Fan, 8 LEDs", ComponentShape::Fan, 8),
    ("Fan, 9 LEDs", ComponentShape::Fan, 9),
    ("Fan, 12 LEDs", ComponentShape::Fan, 12),
    ("Fan, 16 LEDs", ComponentShape::Fan, 16),
    ("Fan, 18 LEDs", ComponentShape::Fan, 18),
    ("Fan, 20 LEDs", ComponentShape::Fan, 20),
    ("Fan, 24 LEDs", ComponentShape::Fan, 24),
    ("Fan, 34 LEDs (dual ring)", ComponentShape::Fan, 34),
    ("Strip, 10 LEDs", ComponentShape::Strip, 10),
    ("Strip, 20 LEDs", ComponentShape::Strip, 20),
    ("Strip, 30 LEDs", ComponentShape::Strip, 30),
    ("Strip, 60 LEDs", ComponentShape::Strip, 60),
];

/// Fan size on the canvas, in canvas widths (height follows the canvas aspect so the
/// ring is round).
const FAN_W: f32 = 0.06;
const STRIP_H: f32 = 0.026;
const GAP: f32 = 0.008;

pub fn validate(chain: &[Component]) -> Result<(), String> {
    if chain.len() > MAX_COMPONENTS {
        return Err("Too many fans and strips on one header".into());
    }
    if chain
        .iter()
        .any(|c| c.leds == 0 || c.leds > MAX_COMPONENT_LEDS)
    {
        return Err("A fan or strip has an LED count out of range".into());
    }
    Ok(())
}

/// Total LEDs on the chain.
pub fn chain_length(chain: &[Component]) -> u16 {
    chain.iter().fold(0u16, |n, c| n.saturating_add(c.leds))
}

impl DeviceSettings {
    /// LEDs on an adjustable part: its fans and strips if any were added, else the
    /// typed count.
    pub fn strip_length(&self, part: &str) -> Option<u16> {
        match self.components.get(part) {
            Some(chain) if !chain.is_empty() => Some(chain_length(chain)),
            _ => self.strip_lengths.get(part).copied(),
        }
    }
}

fn width(c: &Component) -> f32 {
    match c.shape {
        ComponentShape::Fan => FAN_W,
        ComponentShape::Strip => (f32::from(c.leds) * 0.008).clamp(0.04, 0.6),
    }
}

/// Part extent (canvas fractions) and LED points (part-local, wire order) for a chain,
/// truncated to `max_leds` like the header itself. `None` for an empty chain.
pub fn chain_layout(chain: &[Component], max_leds: u16) -> Option<([f32; 2], Vec<[f32; 2]>)> {
    if chain.is_empty() {
        return None;
    }
    let fan_h = FAN_W * CANVAS_ASPECT;
    let total_w: f32 = chain.iter().map(width).sum::<f32>() + GAP * (chain.len() as f32 - 1.0);
    let has_fan = chain.iter().any(|c| c.shape == ComponentShape::Fan);
    let total_h = if has_fan { fan_h } else { STRIP_H };
    let mut points = Vec::with_capacity(usize::from(chain_length(chain).min(max_leds)));
    let mut x0 = 0.0;
    'chain: for c in chain {
        let w = width(c);
        let n = usize::from(c.leds);
        for i in 0..n {
            if points.len() >= usize::from(max_leds) {
                break 'chain;
            }
            let p = match c.shape {
                ComponentShape::Fan => {
                    let a =
                        -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::TAU / n as f32;
                    [
                        (x0 + w / 2.0 + 0.4 * w * a.cos()) / total_w,
                        0.5 + 0.4 * (fan_h / total_h) * a.sin(),
                    ]
                }
                ComponentShape::Strip => [(x0 + w * (i as f32 + 0.5) / n as f32) / total_w, 0.5],
            };
            points.push(p);
        }
        x0 += w + GAP;
    }
    Some(([total_w, total_h], points))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAN8: Component = Component {
        shape: ComponentShape::Fan,
        leds: 8,
    };

    #[test]
    fn three_fans_make_three_round_rings_in_order() {
        let chain = [FAN8; 3];
        let (extent, points) = chain_layout(&chain, 120).unwrap();
        assert_eq!(points.len(), 24);
        assert!(
            points
                .iter()
                .all(|p| (0.0..=1.0).contains(&p[0]) && (0.0..=1.0).contains(&p[1]))
        );
        // First LED of each fan at its top, fans left to right.
        assert!(points[0][1] < 0.2 && points[8][1] < 0.2 && points[16][1] < 0.2);
        assert!(points[0][0] < points[8][0] && points[8][0] < points[16][0]);
        // Round on the canvas: ring width equals ring height in canvas pixels.
        let xs = points[..8].iter().map(|p| p[0] * extent[0]);
        let ys = points[..8].iter().map(|p| p[1] * extent[1] / CANVAS_ASPECT);
        let span = |v: Vec<f32>| {
            v.iter().cloned().fold(f32::MIN, f32::max) - v.iter().cloned().fold(f32::MAX, f32::min)
        };
        let (w, h) = (span(xs.collect()), span(ys.collect()));
        assert!((w - h).abs() < 0.01, "w {w} h {h}");
    }

    #[test]
    fn length_and_cap_follow_the_chain() {
        let strip = Component {
            shape: ComponentShape::Strip,
            leds: 30,
        };
        let chain = [FAN8, strip, FAN8];
        assert_eq!(chain_length(&chain), 46);
        assert_eq!(chain_layout(&chain, 20).unwrap().1.len(), 20);
        assert!(chain_layout(&[], 120).is_none());
        let mut s = DeviceSettings::default();
        s.strip_lengths.insert("argb1".into(), 5);
        assert_eq!(s.strip_length("argb1"), Some(5));
        s.components.insert("argb1".into(), chain.to_vec());
        assert_eq!(s.strip_length("argb1"), Some(46), "the chain wins");
        assert!(validate(&chain).is_ok());
        assert!(validate(&[Component { leds: 0, ..FAN8 }]).is_err());
        assert!(validate(&[FAN8; MAX_COMPONENTS + 1]).is_err());
    }
}
