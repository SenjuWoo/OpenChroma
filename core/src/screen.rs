//! How lights follow the screen (docs/DECISIONS.md ADR-031): fast area averages of the
//! captured picture, and the filter that keeps choppy pictures from flickering.
//!
//! The engine keeps the last few pictures with their arrival times in a [`Pictures`]
//! ring. Every device feeds each of them to its own [`Follower`] and reads the colours
//! whenever it is ready to write. The filter is exact for any time step, so a speaker
//! that takes 14 colours a second sees every picture in between instead of a random pick.
//! Devices slower than 8 a second start from the oldest picture kept.

use crate::{GRID_CELLS, GRID_HEIGHT, GRID_WIDTH, Rgb};
use std::time::Instant;

const STRIDE: usize = GRID_WIDTH + 1;

/// A picture as running sums, so the average of any area costs four lookups.
#[derive(Clone, Debug, Default)]
pub struct Sums {
    /// `(GRID_WIDTH + 1) x (GRID_HEIGHT + 1)`; exact in `f32` (at most 255 x 576).
    sums: Vec<[f32; 3]>,
}

impl Sums {
    /// Takes in a grid; anything but a full grid counts as "no picture" (black).
    pub fn load(&mut self, grid: &[Rgb]) {
        self.sums.clear();
        if grid.len() != GRID_CELLS {
            return;
        }
        self.sums.resize(STRIDE, [0.0; 3]);
        for row in grid.as_chunks::<GRID_WIDTH>().0 {
            let mut run = [0.0f32; 3];
            self.sums.push(run);
            for cell in row {
                let above = self.sums[self.sums.len() - STRIDE];
                for i in 0..3 {
                    run[i] += f32::from(cell[i]);
                }
                self.sums.push(std::array::from_fn(|i| above[i] + run[i]));
            }
        }
    }

    /// Area-weighted mean over `region` (`[x0, y0, x1, y1]` fractions of the picture).
    /// Black without a picture or for an empty region.
    pub fn mean(&self, region: [f32; 4]) -> [f32; 3] {
        if self.sums.is_empty() {
            return [0.0; 3];
        }
        let [x0, y0, x1, y1] = region.map(|v| if v.is_finite() { v } else { 0.0 });
        let (w, h) = (GRID_WIDTH as f32, GRID_HEIGHT as f32);
        let (x0, x1) = ((x0 * w).clamp(0.0, w), (x1 * w).clamp(0.0, w));
        let (y0, y1) = ((y0 * h).clamp(0.0, h), (y1 * h).clamp(0.0, h));
        let area = (x1 - x0) * (y1 - y0);
        if area <= 0.0 || x1 <= x0 {
            return [0.0; 3];
        }
        let (a, b, c, d) = (
            self.corner(x0, y0),
            self.corner(x1, y0),
            self.corner(x0, y1),
            self.corner(x1, y1),
        );
        std::array::from_fn(|i| {
            (((d[i] - c[i]) - (b[i] - a[i])) / f64::from(area)).clamp(0.0, 255.0) as f32
        })
    }

    /// The sum over everything left of and above a point, in cells. Bilinear between
    /// cell corners, which is exact because each cell is one flat colour.
    fn corner(&self, x: f32, y: f32) -> [f64; 3] {
        let (cx, cy) = (
            (x as usize).min(GRID_WIDTH - 1),
            (y as usize).min(GRID_HEIGHT - 1),
        );
        let (fx, fy) = (f64::from(x) - cx as f64, f64::from(y) - cy as f64);
        let at = cy * STRIDE + cx;
        let (p, q) = (&self.sums[at..at + 2], &self.sums[at + STRIDE..][..2]);
        std::array::from_fn(|i| {
            let across = |row: &[[f32; 3]]| {
                let (left, right) = (f64::from(row[0][i]), f64::from(row[1][i]));
                left + (right - left) * fx
            };
            let (top, bottom) = (across(p), across(q));
            top + (bottom - top) * fy
        })
    }
}

/// The most recent pictures, oldest overwritten first.
#[derive(Debug, Default)]
pub struct Pictures {
    ring: [Option<(Instant, Sums)>; Self::KEEP],
    /// Pictures taken in so far; picture `n` (from 0) sits in slot `n % KEEP`.
    count: u64,
}

impl Pictures {
    /// Covers every device that takes at least 8 colours a second at 60 pictures a second.
    pub const KEEP: usize = 8;

    pub fn push(&mut self, at: Instant, grid: &[Rgb]) {
        let slot = &mut self.ring[(self.count % Self::KEEP as u64) as usize];
        let (when, sums) = slot.get_or_insert_with(|| (at, Sums::default()));
        *when = at;
        sums.load(grid);
        self.count += 1;
    }

    pub fn count(&self) -> u64 {
        self.count
    }

    /// Every kept picture after the first `seen`, oldest first.
    pub fn since(&self, seen: u64) -> impl Iterator<Item = (Instant, &Sums)> {
        let first = seen.max(self.count.saturating_sub(Self::KEEP as u64));
        (first..self.count).filter_map(|n| {
            let (at, sums) = self.ring[(n % Self::KEEP as u64) as usize].as_ref()?;
            Some((*at, sums))
        })
    }
}

/// How a [`Follower`] moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    /// The user's smoothing time, always applied; 0 follows at once.
    pub smoothing_ms: u32,
    /// Smooths choppy and flickering content further, only while it lasts.
    pub guard: bool,
}

/// Longest time constant of the flicker guard, seconds (each of its two stages).
const GUARD: f32 = 0.25;
/// How long back-and-forth jumps are remembered, seconds.
const MEMORY: f32 = 0.5;
/// Jumps further apart than this are single events (a new window), not low fps.
const SINGLE: f32 = 0.7;
/// The gap between changes at 30 fps and above needs no gliding.
const FLUENT: f32 = 0.034;
/// Longest time constant for one big change (each stage): a hard cut takes 0.3 to 0.5 s.
const EASE: f32 = 0.13;
/// How long that lasts, so the end of the fade is as soft as its start.
const LINGER: f32 = 0.25;
/// Pictures further apart than this (below about 17 fps) do not count as one motion.
const MOTION: f32 = 0.06;
/// A swing that takes this long from one end to the other (2 Hz) is motion, one of less
/// than [`PULSE`] is flicker; in between the guard comes in gradually.
const SWELL: f32 = 0.25;
const PULSE: f32 = 0.12;

/// Follows one colour channel from turning point to turning point, so that it sees the
/// whole swing of a pulse however many pictures it is spread over.
#[derive(Clone, Copy, Debug, Default)]
struct Swing {
    /// The last turning point and the furthest value since.
    from: f32,
    tip: f32,
    up: bool,
    /// Seconds since either.
    since_from: f32,
    since_tip: f32,
    /// Size of the swing before this one; 0 when that was a slow fade.
    size: f32,
}

impl Swing {
    fn still(value: f32) -> Self {
        Self {
            from: value,
            tip: value,
            since_from: SINGLE,
            since_tip: SINGLE,
            ..Self::default()
        }
    }

    /// Takes in the next value. Returns the fade time that hides the swing that just
    /// ended, if it was a quick one that followed another. `fine`: smaller turns are
    /// ignored.
    fn turn(&mut self, value: f32, fine: f32, bright: f32) -> f32 {
        let beyond = if self.up {
            value - self.tip
        } else {
            self.tip - value
        };
        if beyond > 0.0 {
            (self.tip, self.since_tip) = (value, 0.0);
        }
        if beyond >= -fine {
            return 0.0;
        }
        let took = self.since_from - self.since_tip;
        let size = (self.tip - self.from).abs();
        // One flash is no flicker, and one long ago says nothing about this one.
        let before = if self.since_from < SINGLE {
            self.size
        } else {
            0.0
        };
        *self = Self {
            from: self.tip,
            since_from: self.since_tip,
            tip: value,
            since_tip: 0.0,
            up: !self.up,
            size: if took < 2.0 * SWELL { size } else { 0.0 },
        };
        let s = size.min(before) / (4.0 + 0.1 * bright);
        let quick = ((SWELL - took) / (SWELL - PULSE)).clamp(0.0, 1.0);
        GUARD * quick * s * s / (1.0 + s * s)
    }
}

/// One light on its way to the colour of its screen area.
#[derive(Clone, Copy, Debug, Default)]
struct Light {
    target: [f32; 3],
    /// After the first and the second filter stage.
    mid: [f32; 3],
    shown: [f32; 3],
    /// The last visible step, and the colour it led to.
    step: [f32; 3],
    anchor: [f32; 3],
    /// Seconds since that step, and between it and the one before.
    since_step: f32,
    gap: f32,
    /// Sum of the recent steps that turned back on the one before, fading with
    /// [`MEMORY`]. Fluent motion turns in steps too small to see and adds nothing.
    turns: f32,
    /// `turns` as it was before the latest one: a single there-and-back is no flicker.
    unrest: f32,
    /// Fade time that bridges the gap between the steps of a low frame rate.
    glide: f32,
    /// Fade time against quick pulses, fluent or not, and what it is judged by.
    pulse: f32,
    swings: [Swing; 3],
    /// Fade time after a cut.
    ease: f32,
    /// Levels per second between the last two pictures, and seconds since the last one.
    speed: [f32; 3],
    since_aim: f32,
    out: Rgb,
}

fn peak(c: [f32; 3]) -> f32 {
    c[0].abs().max(c[1].abs()).max(c[2].abs())
}

fn minus(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}

impl Light {
    fn still(target: [f32; 3]) -> Self {
        Self {
            target,
            mid: target,
            shown: target,
            anchor: target,
            since_step: SINGLE,
            gap: SINGLE,
            swings: target.map(Swing::still),
            since_aim: SINGLE,
            out: target.map(|v| v.round() as u8),
            ..Self::default()
        }
    }

    fn at_rest(&self) -> bool {
        self.mid == self.target && self.shown == self.target
    }

    /// The guard's current time constant. Below 1 ms it is exactly 0: what is left of an
    /// old one must never reach the division in [`Light::after`].
    fn guard(&self) -> f32 {
        // The eye judges change against brightness: the darker, the more it shows.
        let s = self.unrest / (4.0 + 0.15 * peak(self.shown).max(peak(self.target)));
        let tau = (GUARD * s * s / (1.0 + s * s))
            .max(self.glide)
            .max(self.pulse)
            .max(self.ease);
        if tau < 0.001 { 0.0 } else { tau }
    }

    /// Both filter stages after `dt` seconds with an unchanged target (closed form).
    fn after(&self, dt: f32, motion: Motion) -> ([f32; 3], [f32; 3]) {
        if self.at_rest() {
            return (self.mid, self.shown);
        }
        let second = if motion.guard { self.guard() } else { 0.0 };
        let first = second.max(motion.smoothing_ms as f32 / 1000.0);
        let decay = |tau: f32| if tau > 0.0 { (-dt / tau).exp() } else { 0.0 };
        let (a, b) = (decay(first), decay(second));
        let carry = if first <= 0.0 {
            0.0
        } else if first - second < 0.01 * first {
            dt / first * a
        } else {
            first / (first - second) * (a - b)
        };
        let t = self.target;
        (
            std::array::from_fn(|i| t[i] + (self.mid[i] - t[i]) * a),
            std::array::from_fn(|i| {
                t[i] + (self.shown[i] - t[i]) * b + (self.mid[i] - t[i]) * carry
            }),
        )
    }

    fn advance(&mut self, dt: f32, motion: Motion) {
        (self.mid, self.shown) = self.after(dt, motion);
        self.since_step += dt;
        // The low fps is over: let go, gently, so the rest of the fade does not jump.
        if self.since_step > SINGLE {
            self.glide *= (-dt / MEMORY).exp();
        }
        for swing in &mut self.swings {
            swing.since_from += dt;
            swing.since_tip += dt;
        }
        self.since_aim += dt;
        self.pulse *= (-dt / MEMORY).exp();
        self.ease *= (-dt / LINGER).exp();
        if self.turns > 0.0 {
            let k = (-dt / MEMORY).exp();
            self.unrest *= k;
            self.turns *= k;
            if self.turns < 0.01 {
                (self.turns, self.unrest) = (0.0, 0.0);
            }
        }
    }

    fn aim(&mut self, target: [f32; 3]) {
        let last = std::mem::replace(&mut self.target, target);
        let bright = peak(target).max(peak(last));
        for (swing, value) in self.swings.iter_mut().zip(target) {
            self.pulse = self
                .pulse
                .max(swing.turn(value, 1.0 + 0.015 * bright, bright));
        }
        let step = minus(target, last);
        let size = peak(step);
        // A cut is a step the motion so far does not explain, judged against brightness.
        // It must not depend on how far the light lags behind: easing makes it lag, and
        // the lag would keep the easing alive.
        let since = std::mem::take(&mut self.since_aim);
        let expected = if since < MOTION { since } else { 0.0 };
        let surprise = peak(std::array::from_fn(|i| step[i] - self.speed[i] * expected));
        self.speed = step.map(|v| v / since.max(0.004));
        let cut = (surprise / (12.0 + 0.1 * bright)).powi(4);
        self.ease = self.ease.max(EASE * cut / (1.0 + cut));
        // Smaller changes do not show as a step.
        let visible = 1.5 + 0.03 * bright;
        if size <= visible {
            return;
        }
        let gap = std::mem::take(&mut self.since_step);
        // A step from long ago says nothing about this one.
        let back = (0..3).map(|i| step[i] * self.step[i]).sum::<f32>() < 0.0;
        if back && gap < SINGLE {
            self.unrest = self.unrest.max(self.turns);
            self.turns += (size - visible).min(peak(self.step));
        }
        // Low fps: again and again a step after a pause in which the colour stood still.
        let paused = peak(minus(last, self.anchor)) <= visible;
        self.glide = if paused && gap < SINGLE && self.gap < SINGLE {
            ((gap.min(self.gap) - FLUENT).max(0.0) * 1.3).min(GUARD)
        } else {
            0.0
        };
        self.gap = gap;
        self.step = step;
        self.anchor = target;
    }
}

/// Moves the lights of one device toward the colours of their screen areas.
#[derive(Clone, Debug, Default)]
pub struct Follower {
    lights: Vec<Light>,
    at: Option<Instant>,
}

impl Follower {
    /// Forgets everything: the next [`Follower::feed`] shows its colours at once.
    pub fn reset(&mut self) {
        self.lights.clear();
        self.at = None;
    }

    /// A new picture arrived at `at`; `targets` yields one colour per light. A different
    /// number of lights starts over.
    pub fn feed(
        &mut self,
        at: Instant,
        motion: Motion,
        targets: impl ExactSizeIterator<Item = [f32; 3]>,
    ) {
        if self.lights.len() != targets.len() {
            self.lights.clear();
            self.lights.extend(targets.map(Light::still));
            self.at = Some(at);
            return;
        }
        self.advance(at, motion);
        for (light, target) in self.lights.iter_mut().zip(targets) {
            light.aim(target);
        }
    }

    fn advance(&mut self, now: Instant, motion: Motion) {
        let dt = self
            .at
            .map_or(0.0, |at| now.saturating_duration_since(at).as_secs_f32());
        if dt > 0.0 {
            self.at = Some(now);
            for light in &mut self.lights {
                light.advance(dt, motion);
            }
        }
    }

    /// The colours at `now` plus `ahead` seconds: a device holds each colour for a while,
    /// so it is given the one from the middle of that time. Returns whether every light
    /// has arrived, so looking again without a new picture would show the same.
    pub fn look(&mut self, now: Instant, ahead: f32, motion: Motion, out: &mut Vec<Rgb>) -> bool {
        self.advance(now, motion);
        out.clear();
        let mut arrived = true;
        for light in &mut self.lights {
            let (mid, shown) = light.after(ahead, motion);
            let left = |c: [f32; 3]| peak(minus(light.target, c));
            if left(mid) < 0.5 && left(shown) < 0.5 {
                light.mid = light.target;
                light.shown = light.target;
                light.out = settle(light.out, light.target, motion.guard);
            } else {
                arrived = false;
                light.out = settle(light.out, shown, motion.guard);
            }
            out.push(light.out);
        }
        arrived
    }
}

/// Rounds to whole levels. The guard keeps a level until the colour is clearly past it,
/// so a dark colour between two levels does not blink.
fn settle(out: Rgb, colour: [f32; 3], guard: bool) -> Rgb {
    std::array::from_fn(|i| {
        if guard && (colour[i] - f32::from(out[i])).abs() < 0.8 {
            out[i]
        } else {
            colour[i].round() as u8
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::average;
    use std::time::Duration;

    #[test]
    fn sums_give_the_same_means_as_walking_the_cells() {
        let mut seed = 7u32;
        let mut next = || {
            seed = crate::effect::hash(seed.wrapping_add(0x9E37_79B9));
            seed
        };
        let grid: Vec<Rgb> = (0..GRID_CELLS)
            .map(|_| next().to_le_bytes()[..3].try_into().unwrap())
            .collect();
        let mut sums = Sums::default();
        sums.load(&grid);
        let unit = |v: u32| (v % 1000) as f32 / 999.0;
        for _ in 0..2000 {
            let (x, y) = (unit(next()), unit(next()));
            let (w, h) = (0.01 + unit(next()) * 0.4, 0.01 + unit(next()) * 0.4);
            let region = [x - w, y - h, x + w, y + h];
            let (slow, fast) = (average(&grid, region), sums.mean(region));
            for i in 0..3 {
                assert!(
                    (f32::from(slow[i]) - fast[i]).abs() <= 0.6,
                    "{region:?}: {slow:?} {fast:?}"
                );
            }
        }
        let spot = sums.mean([0.95, 0.95, 0.9502, 0.9502]);
        let cell = grid[GRID_WIDTH * 17 + 30];
        for i in 0..3 {
            assert!((spot[i] - f32::from(cell[i])).abs() < 1.0, "tiny area");
        }
        assert_eq!(sums.mean([0.5, 0.0, 0.5, 1.0]), [0.0; 3], "empty region");
        assert_eq!(sums.mean([0.9, 0.9, 0.1, 0.1]), [0.0; 3], "turned region");
        assert_eq!(sums.mean([f32::NAN; 4]), [0.0; 3]);
        sums.load(&[]);
        assert_eq!(sums.mean([0.0, 0.0, 1.0, 1.0]), [0.0; 3], "no picture");
    }

    #[test]
    fn pictures_keep_the_newest_and_hand_out_only_new_ones() {
        let t0 = Instant::now();
        let mut p = Pictures::default();
        assert_eq!(p.since(0).count(), 0);
        for n in 0..11u8 {
            p.push(t0 + Duration::from_millis(n.into()), &[[n; 3]; GRID_CELLS]);
        }
        let seen: Vec<u8> = p
            .since(0)
            .map(|(_, s)| s.mean([0.0, 0.0, 1.0, 1.0])[0] as u8)
            .collect();
        assert_eq!(seen, [3, 4, 5, 6, 7, 8, 9, 10]);
        assert_eq!(p.since(9).count(), 2);
        assert_eq!(p.since(p.count()).count(), 0);
    }

    // ---- what the lights do with typical content ----

    /// Nearly no smoothing, which makes low frame rates the worst.
    const FAST: Motion = Motion {
        smoothing_ms: 11,
        guard: true,
    };
    /// Seconds between two writes of slow speakers and of a fast keyboard.
    const SPEAKERS: f32 = 0.0705;
    const KEYS: f32 = 0.0185;

    /// Plays `content(frame)` at `fps` for `secs` to a light that is written every
    /// `every` seconds. Returns what the light showed, one value per write.
    fn play(
        content: impl Fn(u32) -> f32,
        fps: f32,
        every: f32,
        secs: f32,
        motion: Motion,
    ) -> Vec<f32> {
        let t0 = Instant::now();
        let at = |s: f32| t0 + Duration::from_secs_f32(s);
        let mut follower = Follower::default();
        let (mut frame, mut out, mut shown) = (0u32, Vec::new(), Vec::new());
        let mut now = 0.0;
        while now < secs {
            while frame as f32 / fps <= now {
                let v = content(frame);
                follower.feed(at(frame as f32 / fps), motion, [[v; 3]].into_iter());
                frame += 1;
            }
            follower.look(at(now), every / 2.0, motion, &mut out);
            shown.push(f32::from(out[0][0]));
            now += every;
        }
        shown
    }

    /// The same for OpenChroma 0.6.0: one fade step toward the newest picture per write.
    fn play_old(content: impl Fn(u32) -> f32, fps: f32, every: f32, secs: f32) -> Vec<f32> {
        let k = 1.0 - (-every * 1000.0 / FAST.smoothing_ms as f32).exp();
        let mut state = content(0);
        let (mut shown, mut now) = (Vec::new(), 0.0f32);
        while now < secs {
            state += (content((now * fps) as u32) - state) * k;
            shown.push(state.round());
            now += every;
        }
        shown
    }

    /// Largest jump between two writes once the first `skip` seconds are over.
    fn jump(shown: &[f32], every: f32, skip: f32) -> f32 {
        let from = (skip / every) as usize;
        shown[from..]
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max)
    }

    fn noise(frame: u32) -> f32 {
        90.0 + (crate::effect::hash(frame) % 61) as f32
    }

    #[test]
    fn choppy_content_no_longer_flickers() {
        let flip = |n: u32| if n.is_multiple_of(2) { 60.0 } else { 180.0 };
        for every in [SPEAKERS, KEYS] {
            for fps in [
                4.0, 5.0, 8.0, 10.0, 12.0, 14.0, 15.0, 20.0, 24.0, 30.0, 60.0,
            ] {
                let old = jump(&play_old(flip, fps, every, 6.0), every, 1.0);
                let new = jump(&play(flip, fps, every, 6.0, FAST), every, 1.0);
                println!("flip  {fps:>4} fps, write {every}: jump {old:>5} -> {new}");
                assert!(old >= 60.0, "0.6.0 let {fps} fps through: {old}");
                assert!(new <= old * 0.2, "{fps} fps: {old} -> {new}");
                let old = jump(&play_old(noise, fps, every, 6.0), every, 1.0);
                let new = jump(&play(noise, fps, every, 6.0, FAST), every, 1.0);
                println!("noise {fps:>4} fps, write {every}: jump {old:>5} -> {new}");
                assert!(new <= old * 0.35, "{fps} fps noise: {old} -> {new}");
            }
        }
    }

    #[test]
    fn a_low_fps_fade_becomes_a_glide() {
        // Eight big steps up at 8 fps, then still.
        let steps = |n: u32| 20.0 + 25.0 * n.min(8) as f32;
        let old = jump(&play_old(steps, 8.0, KEYS, 2.5), KEYS, 0.3);
        let new = play(steps, 8.0, KEYS, 2.5, FAST);
        println!("steps: jump {old} -> {}", jump(&new, KEYS, 0.3));
        assert!(jump(&new, KEYS, 0.3) <= old * 0.3);
        assert_eq!(new.last(), Some(&220.0), "arrives");
    }

    #[test]
    fn fluent_content_stays_as_quick_as_the_user_set_it() {
        // A 60 fps pan across the whole range in half a second.
        let pan = |n: u32| 20.0 + (n as f32 * 6.5).min(200.0);
        let plain = Motion {
            guard: false,
            ..FAST
        };
        let (a, b) = (
            play(pan, 60.0, KEYS, 1.0, plain),
            play(pan, 60.0, KEYS, 1.0, FAST),
        );
        let worst = a
            .iter()
            .zip(&b)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst <= 4.0, "guard changed a fluent pan by {worst}");
    }

    /// The longest a big change may take to be nearly there.
    const SOON: f32 = 0.5;

    #[test]
    fn a_cut_is_a_quick_fade() {
        for (from, to) in [(40.0, 200.0), (200.0, 40.0), (0.0, 255.0), (255.0, 0.0)] {
            let cut = |n: u32| if n < 90 { from } else { to };
            let shown = play(cut, 60.0, KEYS, 3.0, FAST);
            let share = jump(&shown, KEYS, 0.0) / f32::abs(to - from);
            let took = when(&shown, KEYS, 1.5, |v| {
                (v - to).abs() <= 0.1 * f32::abs(to - from)
            });
            println!("cut {from} -> {to}: largest step {share:.2} of it, 90 % after {took:.2} s");
            assert!(share <= 0.2, "{from} -> {to} still jumps by {share}");
            assert!(took <= SOON, "{from} -> {to} took {took} s");
            assert_eq!(shown.last(), Some(&to));
        }
        // Speakers have only a few writes for it.
        let cut = |n: u32| if n < 90 { 80.0 } else { 150.0 };
        let shown = play(cut, 60.0, SPEAKERS, 3.0, FAST);
        println!(
            "cut 80 -> 150 on speakers: jump {}",
            jump(&shown, SPEAKERS, 0.0)
        );
        assert!(jump(&shown, SPEAKERS, 0.0) <= 28.0, "{shown:?}");
        // An explosion: the change takes four pictures.
        for every in [SPEAKERS, KEYS] {
            let burst = |n: u32| 40.0 + 40.0 * n.saturating_sub(90).min(4) as f32;
            let shown = play(burst, 60.0, every, 3.0, FAST);
            println!("burst, write {every}: jump {}", jump(&shown, every, 0.0));
            assert!(jump(&shown, every, 0.0) <= 160.0 * 0.4, "{shown:?}");
        }
        // A small change is there with the next writes.
        let nudge = |n: u32| if n < 90 { 120.0 } else { 130.0 };
        let shown = play(nudge, 60.0, KEYS, 2.0, FAST);
        let took = when(&shown, KEYS, 1.5, |v| v >= 129.0);
        assert!(took <= 0.1, "small change took {took} s");
    }

    /// Highest minus lowest value over the second half.
    fn depth(shown: &[f32]) -> f32 {
        let late = &shown[shown.len() / 2..];
        late.iter().copied().fold(0.0, f32::max) - late.iter().copied().fold(255.0, f32::min)
    }

    #[test]
    fn quick_pulses_become_a_steady_light() {
        let wave = |hz: f32, n: u32| (n as f32 / 60.0 * hz * std::f32::consts::TAU).sin();
        let plain = Motion {
            guard: false,
            ..FAST
        };
        for every in [SPEAKERS, KEYS] {
            // Big fluent pulses, then the shimmer of HDR highlights: small and fast.
            for (hz, size, most) in [
                (4.0, 80.0, 0.15),
                (5.0, 80.0, 0.12),
                (6.0, 40.0, 0.12),
                (8.0, 80.0, 0.1),
                (12.0, 80.0, 0.1),
                (8.0, 8.0, 0.35),
                (12.0, 8.0, 0.3),
                (20.0, 6.0, 0.4),
            ] {
                let pulse = |n: u32| 110.0 + size * wave(hz, n);
                let on = depth(&play(pulse, 60.0, every, 6.0, FAST));
                // Speakers sample some of these at one phase; compare with the content.
                let off = depth(&play(pulse, 60.0, KEYS, 6.0, plain));
                println!("pulse {hz} Hz +-{size}, write {every}: depth {off} -> {on}");
                assert!(
                    on <= (off * most).max(2.0),
                    "{hz} Hz +-{size}: {off} -> {on}"
                );
            }
            // A muzzle flash every 0.3 s.
            let flash = |n: u32| 50.0 + 170.0 * (-((n % 18) as f32) / 4.0).exp();
            let off = depth(&play(flash, 60.0, KEYS, 6.0, plain));
            let on = depth(&play(flash, 60.0, every, 6.0, FAST));
            println!("flashes, write {every}: depth {off} -> {on}");
            assert!(on <= off * 0.25);
        }
    }

    /// Easing must end by itself, whatever the content does after the cut.
    #[test]
    fn a_cut_before_a_swell_does_not_flatten_it() {
        for (hz, size, mid) in [
            (1.4, 100.0, 128.0),
            (1.25, 110.0, 128.0),
            (1.5, 90.0, 120.0),
        ] {
            let swell = |t: f32| mid + size * (t * hz * std::f32::consts::TAU).sin();
            for every in [SPEAKERS, KEYS] {
                let calm = depth(&play(|n| swell(n as f32 / 60.0), 60.0, every, 12.0, FAST));
                for start in [0.0, 255.0] {
                    let cut = |n: u32| match n as f32 / 60.0 {
                        t if t < 2.99 => start,
                        t => swell(t - 2.99),
                    };
                    let after = depth(&play(cut, 60.0, every, 12.0, FAST));
                    assert!(
                        after >= calm - 3.0,
                        "{hz} Hz from {start}: {calm} -> {after}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_flash_after_a_slow_fade_is_no_flicker() {
        let content = |n: u32| match n as f32 / 60.0 {
            t if t < 1.0 => 200.0,
            t if t < 7.0 => 200.0 - 25.0 * (t - 1.0),
            t if (7.1..7.2).contains(&t) => 200.0,
            _ => 50.0,
        };
        let shown = play(content, 60.0, KEYS, 10.0, FAST);
        let took = when(&shown, KEYS, 7.2, |v| v <= 65.0);
        assert!(took <= SOON, "dark again after {took} s");
    }

    #[test]
    fn shimmer_on_top_of_a_pan_does_not_hold_it_back() {
        let pan = |n: u32| {
            let shimmer = if n.is_multiple_of(2) { 3.0 } else { -3.0 };
            20.0 + ((n as f32 - 60.0).max(0.0) * 3.0).min(180.0) + shimmer
        };
        let shown = play(pan, 60.0, KEYS, 4.0, FAST);
        let took = when(&shown, KEYS, 2.0, |v| v >= 185.0);
        assert!(took <= 0.35, "the pan arrives {took} s late");
        // The whole range in a quarter of a second, on its own.
        let whip = |n: u32| 20.0 + ((n as f32 - 60.0).max(0.0) * 13.4).min(200.0);
        let shown = play(whip, 60.0, KEYS, 4.0, FAST);
        let took = when(&shown, KEYS, 1.25, |v| v >= 200.0);
        assert!(took <= 0.1, "the fast pan arrives {took} s late");
    }

    /// First time (seconds) from `from` on at which `there` holds.
    fn when(shown: &[f32], every: f32, from: f32, there: impl Fn(f32) -> bool) -> f32 {
        let at = shown
            .iter()
            .enumerate()
            .position(|(i, v)| i as f32 * every >= from && there(*v));
        at.expect("never") as f32 * every - from
    }

    #[test]
    fn swells_keep_their_depth() {
        // Water, fire, a siren, a moving camera; 10 fps is the studio's preview.
        let plain = Motion {
            guard: false,
            ..FAST
        };
        for (fps, hz, depth, least) in [
            (60.0, 1.0, 60.0, 0.95),
            (60.0, 2.0, 60.0, 0.9),
            (60.0, 2.0, 90.0, 0.9),
            (60.0, 1.5, 110.0, 0.95),
            (30.0, 2.0, 60.0, 0.9),
            (30.0, 1.5, 80.0, 0.9),
            (24.0, 1.5, 80.0, 0.8),
            (60.0, 1.0, 90.0, 0.95),
            (30.0, 1.0, 60.0, 0.9),
            (24.0, 1.0, 60.0, 0.85),
            (10.0, 1.0, 60.0, 0.6),
        ] {
            let swell =
                |n: u32| 110.0 + depth * (n as f32 / fps * hz * std::f32::consts::TAU).sin();
            for every in [SPEAKERS, KEYS] {
                let range = |motion| self::depth(&play(swell, fps, every, 6.0, motion));
                let (off, on) = (range(plain), range(FAST));
                println!("swell {fps} fps, {hz} Hz, write {every}: depth {off} -> {on}");
                assert!(on >= off * least);
            }
        }
    }

    #[test]
    fn a_few_changes_close_together_stay_quick() {
        for every in [SPEAKERS, KEYS] {
            let soon = SOON + every;
            // Up in two cuts half a second apart; then to a window and back.
            for gap in [0.3, 0.45, 0.6, 0.9] {
                let second = 1.0 + gap;
                let cuts = move |n: u32| match n as f32 / 60.0 {
                    t if t < 1.0 => 40.0,
                    t if t < second => 120.0,
                    _ => 200.0,
                };
                let took = when(&play(cuts, 60.0, every, 4.0, FAST), every, second, |v| {
                    v >= 192.0
                });
                assert!(took <= soon, "second cut after {gap} s took {took} s");
                let visit = move |n: u32| match n as f32 / 60.0 {
                    t if (1.0..second).contains(&t) => 200.0,
                    _ => 40.0,
                };
                let took = when(&play(visit, 60.0, every, 4.0, FAST), every, second, |v| {
                    v <= 48.0
                });
                assert!(took <= soon, "back after {gap} s took {took} s");
            }
            // Something bright glides past in 400 ms.
            let pass = |n: u32| {
                let t = (n as f32 / 60.0 - 1.0) / 0.4;
                let there = (0.0..1.0).contains(&t);
                20.0 + if there {
                    180.0 * (t * std::f32::consts::PI).sin()
                } else {
                    0.0
                }
            };
            let took = when(&play(pass, 60.0, every, 4.0, FAST), every, 1.4, |v| {
                v <= 25.0
            });
            assert!(took <= soon, "dark again after {took} s");
        }
    }

    /// Lights that have already seen a window switch, a cut or low fps, long ago.
    #[test]
    fn what_happened_earlier_does_not_slow_the_next_change() {
        let sec = |n: u32| n as f32 / 60.0;
        for every in [SPEAKERS, KEYS] {
            let soon = SOON + every;
            // A window opens, closes 4 s later and opens again.
            for gap in [0.3, 0.5, 0.65, 1.0] {
                let again = 5.0 + gap;
                let visits = move |n: u32| match sec(n) {
                    t if t < 1.0 || (5.0..again).contains(&t) => 40.0,
                    _ => 200.0,
                };
                let shown = play(visits, 60.0, every, again + 2.0, FAST);
                let took = when(&shown, every, again, |v| v >= 192.0);
                assert!(took <= soon, "open again after {gap} s took {took} s");
            }
            // A bright object with a hard edge passes, then once more.
            let pass = |n: u32| match sec(n) {
                t if (1.0..1.4).contains(&t) || (4.4..4.8).contains(&t) => 200.0,
                _ => 40.0,
            };
            let shown = play(pass, 60.0, every, 7.0, FAST);
            let took = when(&shown, every, 4.8, |v| v <= 48.0);
            assert!(took <= soon, "dark after the second pass took {took} s");
            // A cut every second, again and again.
            let cuts = |n: u32| {
                if (n / 60).is_multiple_of(2) {
                    40.0
                } else {
                    200.0
                }
            };
            let shown = play(cuts, 60.0, every, 10.0, FAST);
            let took = when(&shown, every, 9.0, |v| v >= 192.0);
            assert!(took <= soon, "a cut every second: the last took {took} s");

            // Three quick cuts or an 8 fps fade, then something gentle.
            let swell = |t: f32| 30.0 * (t * std::f32::consts::TAU).sin();
            let three = move |n: u32| match sec(n) {
                t if t < 1.0 => 40.0,
                t if t < 1.4 => 80.0,
                t if t < 1.8 => 120.0,
                t => 160.0 + swell(t - 1.8),
            };
            let fade = move |n: u32| match sec(n) {
                t if t < 2.0 => 40.0 + 15.0 * (t * 8.0).floor(),
                t => 160.0 + swell(t),
            };
            let depth = |shown: &[f32]| {
                let late = &shown[(4.5 / every) as usize..];
                late.iter().copied().fold(0.0, f32::max)
                    - late.iter().copied().fold(255.0, f32::min)
            };
            for (name, shown) in [
                ("cuts", play(three, 60.0, every, 9.0, FAST)),
                ("fade", play(fade, 60.0, every, 9.0, FAST)),
            ] {
                println!("after {name}, write {every}: depth 60 -> {}", depth(&shown));
                assert!(depth(&shown) >= 54.0, "after {name}: {}", depth(&shown));
            }
        }
    }

    /// A guard that has almost let go must not break the maths, at no smoothing either.
    #[test]
    fn minutes_of_small_changes_after_low_fps_still_follow_the_screen() {
        // An 8 fps fade, small changes for a minute and a half, then a cut.
        let content = |n: u32| match n as f32 / 60.0 {
            t if t < 2.0 => 40.0 + 15.0 * (t * 8.0).floor(),
            t if t < 90.0 => 160.0 + (n / 7 % 3) as f32,
            _ => 40.0,
        };
        for smoothing_ms in [0, 1, 11, 200] {
            for guard in [true, false] {
                let motion = Motion {
                    smoothing_ms,
                    guard,
                };
                for every in [SPEAKERS, KEYS] {
                    let shown = play(content, 60.0, every, 95.0, motion);
                    let from = (4.0 / every) as usize;
                    let to = (89.5 / every) as usize;
                    let low = shown[from..to].iter().copied().fold(255.0, f32::min);
                    assert!(low >= 158.0, "{motion:?}: fell to {low}");
                    assert_eq!(shown.last(), Some(&40.0), "{motion:?}");
                }
            }
        }
    }

    #[test]
    fn the_guard_lets_go_when_the_flicker_ends() {
        let content = |n: u32| match n {
            0..30 if n.is_multiple_of(2) => 60.0,
            0..30 => 180.0,
            _ => 200.0,
        };
        let shown = play(content, 10.0, KEYS, 6.0, FAST);
        let after = |s: f32| shown[(s / KEYS) as usize];
        assert!(after(4.0) > 185.0, "one second later: {}", after(4.0));
        assert_eq!(shown.last(), Some(&200.0));
    }

    #[test]
    fn dark_colours_between_two_levels_do_not_blink() {
        let dim = |n: u32| 3.2 + 0.6 * f32::from(u8::from(n.is_multiple_of(2)));
        for every in [SPEAKERS, KEYS] {
            let shown = play(dim, 12.0, every, 3.0, FAST);
            assert_eq!(jump(&shown, every, 0.0), 0.0, "{shown:?}");
        }
    }

    #[test]
    fn a_long_rest_or_coarse_steps_give_the_same_result() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let run = |steps: &[u64]| {
            let (mut f, mut out) = (Follower::default(), Vec::new());
            let motion = Motion {
                smoothing_ms: 200,
                guard: false,
            };
            f.feed(at(0), motion, [[0.0; 3]].into_iter());
            f.feed(at(0), motion, [[200.0; 3]].into_iter());
            for &ms in steps {
                assert!(!f.look(at(ms), 0.0, motion, &mut out));
            }
            out[0][0]
        };
        let fine: Vec<u64> = (1..=300).collect();
        assert_eq!(run(&fine), run(&[300]));
        // 0 ms and no guard: at once.
        let (mut f, mut out) = (Follower::default(), Vec::new());
        let motion = Motion {
            smoothing_ms: 0,
            guard: false,
        };
        f.feed(at(0), motion, [[0.0; 3]].into_iter());
        f.feed(at(5), motion, [[200.0; 3]].into_iter());
        assert!(f.look(at(5), 0.0, motion, &mut out));
        assert_eq!(out, [[200; 3]]);
    }
}
