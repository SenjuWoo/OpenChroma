//! Music analysis (ADR-020 item 3). Pure: no audio API, no clock, no allocation after
//! [`Analyzer::new`], so it is tested with synthetic signals.
//!
//! Each [`Analyzer::frame`] looks at the newest [`WINDOW`] mono samples: Hann window,
//! radix-2 FFT, amplitude per range, slow peak tracking for gain (so quiet and loud music
//! both use 0..1), attack/release smoothing, and a beat time from bass spectral flux.
//! Amplitudes are scaled so a full-scale sine reads 1.0.

use chroma_core::{Audio, effect::BANDS};
use std::f32::consts::PI;

/// Samples per analysis window.
pub const WINDOW: usize = 1024;
/// Lowest band edge, Hz.
pub const LOW_HZ: f32 = 40.0;
/// Highest band edge, Hz.
pub const HIGH_HZ: f32 = 16_000.0;
/// Upper edge of `bass`, lower edge of `mid`.
const BASS_HZ: f32 = 250.0;
/// Upper edge of `mid`, lower edge of `treble`.
const MID_HZ: f32 = 2_000.0;
/// Amplitudes at or below this (about -70 dBFS) are silence.
const FLOOR: f32 = 3e-4;
/// The gain never exceeds `1 / MIN_PEAK`, so hiss just above the floor stays dim.
const MIN_PEAK: f32 = 3e-3;
/// Time constant of the peak tracker's fall, seconds.
const PEAK_FALL: f32 = 3.0;
/// Smoothing time constants, seconds.
const ATTACK: f32 = 0.015;
const RELEASE: f32 = 0.12;
/// Smoothed values below this snap to 0 (below one step of the byte encoding).
const SNAP: f32 = 0.002;
/// Shortest time between two beats.
const REFRACTORY_MS: u64 = 200;
/// Time constant of the flux statistics behind the adaptive beat threshold, seconds.
const FLUX_AVERAGE: f32 = 1.0;
/// Normalised bass flux must exceed `mean + FLUX_K * deviation + FLUX_MIN`.
const FLUX_K: f32 = 1.5;
const FLUX_MIN: f32 = 0.2;
/// Hann equivalent noise bandwidth in bins: power sums are divided by it.
const HANN_ENBW: f32 = 1.5;

/// Iterative radix-2 decimation-in-time FFT of a fixed power-of-two size.
pub struct Fft {
    /// `(cos, -sin)` of `2πk/n` for `k < n/2`.
    twiddle: Vec<(f32, f32)>,
    /// Bit-reversed index of every position.
    reversed: Vec<usize>,
}

impl Fft {
    /// `n` must be a power of two.
    pub fn new(n: usize) -> Self {
        debug_assert!(n.is_power_of_two());
        let bits = n.trailing_zeros();
        let twiddle = (0..n / 2)
            .map(|k| {
                let angle = 2.0 * PI * k as f32 / n as f32;
                (angle.cos(), -angle.sin())
            })
            .collect();
        let reversed = (0..n)
            .map(|i| {
                if bits == 0 {
                    0
                } else {
                    i.reverse_bits() >> (usize::BITS - bits)
                }
            })
            .collect();
        Self { twiddle, reversed }
    }

    /// Transforms `re` + i·`im` in place. Both slices must have the size given to `new`.
    pub fn run(&self, re: &mut [f32], im: &mut [f32]) {
        let n = self.reversed.len();
        if re.len() != n || im.len() != n {
            return;
        }
        for (i, &j) in self.reversed.iter().enumerate() {
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            for start in (0..n).step_by(len) {
                for k in 0..half {
                    let (wr, wi) = self.twiddle[k * step];
                    let (a, b) = (start + k, start + k + half);
                    let tr = re[b] * wr - im[b] * wi;
                    let ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
            len *= 2;
        }
    }
}

/// The 17 edges of the 16 log-spaced bands, `LOW_HZ` to `HIGH_HZ`.
pub fn band_edges() -> [f32; BANDS + 1] {
    let ratio = HIGH_HZ / LOW_HZ;
    std::array::from_fn(|i| LOW_HZ * ratio.powf(i as f32 / BANDS as f32))
}

/// Half-open bin range `lo..hi`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Bins {
    lo: usize,
    hi: usize,
}

/// Bins whose centre lies in `low_hz..high_hz`. A range narrower than a bin takes the bin
/// nearest its geometric centre, so below about 100 Hz neighbouring bands can share a
/// bin (1024 samples resolve about 47 Hz).
fn bins(low_hz: f32, high_hz: f32, bin_hz: f32) -> Bins {
    let last = WINDOW / 2;
    let lo = ((low_hz / bin_hz).ceil() as usize).clamp(1, last);
    let hi = ((high_hz / bin_hz).ceil() as usize).clamp(lo, last + 1);
    if hi > lo {
        return Bins { lo, hi };
    }
    let centre = (((low_hz * high_hz).sqrt() / bin_hz).round() as usize).clamp(1, last);
    Bins {
        lo: centre,
        hi: centre + 1,
    }
}

/// Slow peak tracker: maps a raw amplitude to 0..1 relative to the recent peak.
#[derive(Clone, Copy, Debug)]
struct Gain {
    peak: f32,
}

impl Gain {
    const fn new() -> Self {
        Self { peak: MIN_PEAK }
    }

    fn apply(&mut self, raw: f32, dt: f32) -> f32 {
        self.peak = raw.max(self.peak * (-dt / PEAK_FALL).exp()).max(MIN_PEAK);
        if raw <= FLOOR {
            0.0
        } else {
            ((raw - FLOOR) / (self.peak - FLOOR)).clamp(0.0, 1.0)
        }
    }
}

/// Attack/release smoothing toward `target`, snapping tiny values to 0.
fn smooth(current: f32, target: f32, dt: f32) -> f32 {
    let tau = if target > current { ATTACK } else { RELEASE };
    let next = current + (target - current) * (1.0 - (-dt / tau).exp());
    if next < SNAP { 0.0 } else { next.min(1.0) }
}

/// Per-frame context for [`Beats::step`].
#[derive(Clone, Copy, Debug)]
struct BeatInput {
    bass: Bins,
    /// Bass peak amplitude: flux is measured relative to it, so loudness does not matter.
    scale: f32,
    dt: f32,
    now_ms: u64,
    audible: bool,
}

/// Beat detector on bass spectral flux with an adaptive threshold.
#[derive(Clone, Debug)]
struct Beats {
    previous: [f32; WINDOW / 2 + 1],
    mean: f32,
    deviation: f32,
    last_ms: u64,
}

impl Beats {
    const fn new() -> Self {
        Self {
            previous: [0.0; WINDOW / 2 + 1],
            mean: 0.0,
            deviation: 0.0,
            last_ms: 0,
        }
    }

    /// Feeds one frame's bin magnitudes; returns whether the frame starts a beat. Nothing
    /// starts a beat while the signal is not audible.
    fn step(&mut self, magnitudes: &[f32], frame: BeatInput) -> bool {
        let BeatInput {
            bass,
            scale,
            dt,
            now_ms,
            audible,
        } = frame;
        let mut flux = 0.0;
        for k in bass.lo..bass.hi {
            flux += (magnitudes[k] - self.previous[k]).max(0.0);
            self.previous[k] = magnitudes[k];
        }
        let flux = flux / scale;
        let threshold = self.mean + FLUX_K * self.deviation + FLUX_MIN;
        let free = self.last_ms == 0 || now_ms.saturating_sub(self.last_ms) >= REFRACTORY_MS;
        let beat = audible && flux > threshold && free;
        if beat {
            self.last_ms = now_ms.max(1);
        }
        let blend = 1.0 - (-dt / FLUX_AVERAGE).exp();
        self.deviation += ((flux - self.mean).abs() - self.deviation) * blend;
        self.mean += (flux - self.mean) * blend;
        beat
    }
}

/// Streaming analyser: [`Analyzer::push`] samples as they arrive, [`Analyzer::frame`]
/// about 60 times a second.
pub struct Analyzer {
    rate: u32,
    fft: Fft,
    hann: [f32; WINDOW],
    ring: [f32; WINDOW],
    pos: usize,
    re: [f32; WINDOW],
    im: [f32; WINDOW],
    magnitudes: [f32; WINDOW / 2 + 1],
    all: Bins,
    bass: Bins,
    mid: Bins,
    treble: Bins,
    bands: [Bins; BANDS],
    level_gain: Gain,
    bass_gain: Gain,
    mid_gain: Gain,
    treble_gain: Gain,
    band_gain: Gain,
    beats: Beats,
    out: Audio,
    last_ms: Option<u64>,
}

impl Analyzer {
    /// An analyser for mono samples at `rate` Hz.
    pub fn new(rate: u32) -> Self {
        let hann = std::array::from_fn(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / WINDOW as f32).cos());
        let mut analyzer = Self {
            rate: 0,
            fft: Fft::new(WINDOW),
            hann,
            ring: [0.0; WINDOW],
            pos: 0,
            re: [0.0; WINDOW],
            im: [0.0; WINDOW],
            magnitudes: [0.0; WINDOW / 2 + 1],
            all: Bins::default(),
            bass: Bins::default(),
            mid: Bins::default(),
            treble: Bins::default(),
            bands: [Bins::default(); BANDS],
            level_gain: Gain::new(),
            bass_gain: Gain::new(),
            mid_gain: Gain::new(),
            treble_gain: Gain::new(),
            band_gain: Gain::new(),
            beats: Beats::new(),
            out: Audio::default(),
            last_ms: None,
        };
        analyzer.set_rate(rate);
        analyzer
    }

    /// Adapts the band layout to a new sample rate; gain and smoothing carry on.
    pub fn set_rate(&mut self, rate: u32) {
        let rate = rate.max(8_000);
        if rate == self.rate {
            return;
        }
        self.rate = rate;
        let bin_hz = rate as f32 / WINDOW as f32;
        let nyquist = rate as f32 / 2.0;
        self.all = bins(LOW_HZ.min(bin_hz), nyquist, bin_hz);
        self.bass = bins(0.0, BASS_HZ, bin_hz);
        self.mid = bins(BASS_HZ, MID_HZ, bin_hz);
        self.treble = bins(MID_HZ, HIGH_HZ.min(nyquist), bin_hz);
        let edges = band_edges();
        self.bands = std::array::from_fn(|i| bins(edges[i], edges[i + 1], bin_hz));
    }

    /// Appends one mono sample.
    pub fn push(&mut self, sample: f32) {
        self.ring[self.pos] = if sample.is_finite() { sample } else { 0.0 };
        self.pos = (self.pos + 1) % WINDOW;
    }

    /// Appends `count` zero samples (time passing with nothing playing).
    pub fn push_silence(&mut self, count: usize) {
        for _ in 0..count.min(WINDOW) {
            self.push(0.0);
        }
    }

    /// Analyses the newest window at wall-clock `now_ms` and returns smoothed levels.
    pub fn frame(&mut self, now_ms: u64) -> Audio {
        let dt = self.last_ms.map_or(1.0 / 60.0, |last| {
            (now_ms.saturating_sub(last) as f32 / 1000.0).clamp(0.0, 0.1)
        });
        self.last_ms = Some(now_ms);
        self.spectrum();

        let raw_level = self.amplitude(self.all);
        let level = self.level_gain.apply(raw_level, dt);
        let bass = self.bass_gain.apply(self.amplitude(self.bass), dt);
        let mid = self.mid_gain.apply(self.amplitude(self.mid), dt);
        let treble = self.treble_gain.apply(self.amplitude(self.treble), dt);
        let mut raw_bands = [0.0; BANDS];
        for (raw, range) in raw_bands.iter_mut().zip(self.bands) {
            *raw = self.amplitude(range);
        }
        let loudest = raw_bands.iter().copied().fold(0.0, f32::max);
        // One gain for all bands keeps the spectrum's shape.
        self.band_gain.apply(loudest, dt);
        let band_peak = self.band_gain.peak;

        self.out.level = smooth(self.out.level, level, dt);
        self.out.bass = smooth(self.out.bass, bass, dt);
        self.out.mid = smooth(self.out.mid, mid, dt);
        self.out.treble = smooth(self.out.treble, treble, dt);
        for (value, raw) in self.out.bands.iter_mut().zip(raw_bands) {
            let target = if raw <= FLOOR {
                0.0
            } else {
                ((raw - FLOOR) / (band_peak - FLOOR)).clamp(0.0, 1.0)
            };
            *value = smooth(*value, target, dt);
        }

        let input = BeatInput {
            bass: self.bass,
            scale: self.bass_gain.peak,
            dt,
            now_ms,
            audible: raw_level > FLOOR,
        };
        if self.beats.step(&self.magnitudes, input) {
            self.out.beat_ms = now_ms;
        }
        self.out
    }

    /// Windowed FFT of the newest samples into `magnitudes` (full-scale sine = 1).
    fn spectrum(&mut self) {
        for i in 0..WINDOW {
            self.re[i] = self.ring[(self.pos + i) % WINDOW] * self.hann[i];
            self.im[i] = 0.0;
        }
        self.fft.run(&mut self.re, &mut self.im);
        let scale = 4.0 / WINDOW as f32;
        for (k, magnitude) in self.magnitudes.iter_mut().enumerate() {
            *magnitude = self.re[k].hypot(self.im[k]) * scale;
        }
    }

    /// Amplitude of the signal in `range`, from the power in its bins.
    fn amplitude(&self, range: Bins) -> f32 {
        let power: f32 = self.magnitudes[range.lo..range.hi]
            .iter()
            .map(|m| m * m)
            .sum();
        (power / HANN_ENBW).sqrt()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    /// Samples between frames: 60 frames a second.
    const HOP: usize = RATE as usize / 60;

    /// Runs `seconds` of `signal(t)` through `analyzer`, calling `each` per frame.
    fn run(
        analyzer: &mut Analyzer,
        start_s: f32,
        seconds: f32,
        signal: impl Fn(f32) -> f32,
        mut each: impl FnMut(f32, Audio),
    ) {
        let frames = (seconds * 60.0).round() as usize;
        for f in 0..frames {
            for s in 0..HOP {
                let t = start_s + (f * HOP + s) as f32 / RATE as f32;
                analyzer.push(signal(t));
            }
            let t = start_s + ((f + 1) * HOP) as f32 / RATE as f32;
            let audio = analyzer.frame((t * 1000.0).round() as u64 + 1_000_000);
            each(t, audio);
        }
    }

    /// Deterministic noise in -1..1.
    fn noise(t: f32) -> f32 {
        let n = (t * RATE as f32) as u32;
        let x = n
            .wrapping_mul(1_103_515_245)
            .wrapping_add(12_345)
            .rotate_left(13);
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    /// Bass, mid and treble partials with a slow swell, peak about `gain`.
    fn music(gain: f32) -> impl Fn(f32) -> f32 {
        move |t: f32| {
            let swell = 0.6 + 0.4 * (2.0 * PI * 0.5 * t).sin();
            let tone = 0.5 * (2.0 * PI * 80.0 * t).sin()
                + 0.3 * (2.0 * PI * 440.0 * t).sin()
                + 0.2 * (2.0 * PI * 3_000.0 * t).sin();
            gain * swell * tone
        }
    }

    #[test]
    fn fft_finds_a_sine_bin() {
        let fft = Fft::new(WINDOW);
        for bin in [1, 37, 200, 511] {
            let mut re: Vec<f32> = (0..WINDOW)
                .map(|i| (2.0 * PI * bin as f32 * i as f32 / WINDOW as f32).sin())
                .collect();
            let mut im = vec![0.0; WINDOW];
            fft.run(&mut re, &mut im);
            let magnitude = |k: usize| re[k].hypot(im[k]);
            let peak = (0..=WINDOW / 2)
                .max_by(|&a, &b| magnitude(a).total_cmp(&magnitude(b)))
                .unwrap();
            assert_eq!(peak, bin);
            let expected = WINDOW as f32 / 2.0;
            assert!(
                (magnitude(bin) - expected).abs() < expected * 1e-3,
                "{}",
                magnitude(bin)
            );
            // Everything else is numerical noise.
            for k in (0..=WINDOW / 2).filter(|&k| k != bin) {
                assert!(magnitude(k) < 0.05, "bin {k}: {}", magnitude(k));
            }
        }
        // Matches a direct DFT on an arbitrary signal.
        let signal: Vec<f32> = (0..WINDOW).map(|i| noise(i as f32 / RATE as f32)).collect();
        let (mut re, mut im) = (signal.clone(), vec![0.0; WINDOW]);
        fft.run(&mut re, &mut im);
        for k in [0, 3, 100, 512] {
            let (mut dr, mut di) = (0.0f64, 0.0f64);
            for (i, &x) in signal.iter().enumerate() {
                let angle = -2.0 * std::f64::consts::PI * (k * i) as f64 / WINDOW as f64;
                dr += f64::from(x) * angle.cos();
                di += f64::from(x) * angle.sin();
            }
            assert!((f64::from(re[k]) - dr).abs() < 0.02, "re {k}");
            assert!((f64::from(im[k]) - di).abs() < 0.02, "im {k}");
        }
    }

    #[test]
    fn bands_are_log_spaced() {
        let edges = band_edges();
        assert!((edges[0] - LOW_HZ).abs() < 1e-3);
        assert!((edges[BANDS] - HIGH_HZ).abs() < 0.5);
        let ratio = edges[1] / edges[0];
        for pair in edges.windows(2) {
            assert!((pair[1] / pair[0] - ratio).abs() < 1e-4, "{pair:?}");
        }
        // Every band maps to bins inside the spectrum, in order.
        let analyzer = Analyzer::new(RATE);
        for pair in analyzer.bands.windows(2) {
            assert!(pair[0].lo <= pair[1].lo && pair[0].hi <= pair[1].hi);
        }
        // A tone at a band's centre lights that band most (from 85 Hz up, where 1024
        // samples resolve each band on its own).
        for band in 2..BANDS {
            let centre = (edges[band] * edges[band + 1]).sqrt();
            let mut analyzer = Analyzer::new(RATE);
            let mut last = Audio::default();
            run(
                &mut analyzer,
                0.0,
                0.5,
                |t| 0.5 * (2.0 * PI * centre * t).sin(),
                |_, a| last = a,
            );
            let loudest = (0..BANDS)
                .max_by(|&a, &b| last.bands[a].total_cmp(&last.bands[b]))
                .unwrap();
            assert_eq!(loudest, band, "{centre} Hz: {:?}", last.bands);
            assert!(last.bands[band] > 0.9);
        }
    }

    #[test]
    fn gain_tracks_quiet_and_loud() {
        let measure = |gain: f32| {
            let mut analyzer = Analyzer::new(RATE);
            let (mut max, mut sum, mut n) = (0.0f32, 0.0, 0);
            run(&mut analyzer, 0.0, 10.0, music(gain), |t, a| {
                assert!((0.0..=1.0).contains(&a.level));
                if t > 4.0 {
                    max = max.max(a.level);
                    sum += a.level;
                    n += 1;
                }
            });
            (max, sum / n as f32)
        };
        let (quiet_max, quiet_mean) = measure(0.02);
        let (loud_max, loud_mean) = measure(0.9);
        assert!(quiet_max > 0.9 && loud_max > 0.9, "{quiet_max} {loud_max}");
        assert!(
            quiet_mean > 0.4 && loud_mean > 0.4,
            "{quiet_mean} {loud_mean}"
        );
        assert!(
            (quiet_mean - loud_mean).abs() < 0.1,
            "{quiet_mean} {loud_mean}"
        );

        // After loud music, quiet music fills the range again within seconds.
        let mut analyzer = Analyzer::new(RATE);
        run(&mut analyzer, 0.0, 5.0, music(0.9), |_, _| {});
        let mut early = 0.0f32;
        let mut late = 0.0f32;
        run(&mut analyzer, 5.0, 20.0, music(0.02), |t, a| {
            if (6.0..7.0).contains(&t) {
                early = early.max(a.level);
            } else if t > 20.0 {
                late = late.max(a.level);
            }
        });
        assert!(early < 0.3, "{early}");
        assert!(late > 0.8, "{late}");
    }

    #[test]
    fn beat_on_kick_train() {
        // 120 BPM kick: 55 Hz with a pitch drop and a fast decay, over quiet hi-hat noise.
        let kick = |t: f32| {
            let since = t % 0.5;
            let envelope = (-since / 0.08).exp();
            let pitch = 55.0 + 60.0 * (-since / 0.02).exp();
            let kick = 0.8 * envelope * (2.0 * PI * pitch * since).sin();
            kick + 0.02 * noise(t)
        };
        let mut analyzer = Analyzer::new(RATE);
        let mut beats = Vec::new();
        let mut last = 0;
        run(&mut analyzer, 0.0, 8.0, kick, |_, a| {
            if a.beat_ms != last {
                last = a.beat_ms;
                beats.push(a.beat_ms);
            }
        });
        assert!((15..=17).contains(&beats.len()), "{beats:?}");
        for pair in beats.windows(2) {
            let gap = pair[1] - pair[0];
            assert!((460..=540).contains(&gap), "{beats:?}");
        }
        // Each beat lands within a frame or two of its kick.
        for &beat in &beats {
            let offset = (beat - 1_000_000) % 500;
            assert!(!(60..=440).contains(&offset), "beat {beat} off the kick");
        }
    }

    #[test]
    fn silence_decays_to_zero() {
        let mut analyzer = Analyzer::new(RATE);
        // Digital silence and faint dither from the start: nothing lights, no beat.
        run(
            &mut analyzer,
            0.0,
            2.0,
            |t| 1e-5 * noise(t),
            |_, a| {
                assert_eq!(a, Audio::default());
            },
        );
        run(&mut analyzer, 2.0, 3.0, music(0.8), |_, _| {});
        let mut after = Audio::default();
        run(&mut analyzer, 5.0, 1.0, |_| 0.0, |_, a| after = a);
        assert_eq!(after.level, 0.0);
        assert_eq!((after.bass, after.mid, after.treble), (0.0, 0.0, 0.0));
        assert!(after.bands.iter().all(|&b| b == 0.0), "{:?}", after.bands);
        // Time passing with no packets at all behaves the same.
        run(&mut analyzer, 6.0, 3.0, music(0.8), |_, _| {});
        let mut audio = Audio::default();
        for f in 0..60u64 {
            analyzer.push_silence(HOP);
            audio = analyzer.frame(1_009_000 + f * 1000 / 60);
        }
        assert_eq!(audio.level, 0.0);
        assert!(audio.bands.iter().all(|&b| b == 0.0));
    }
}
