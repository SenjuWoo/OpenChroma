//! Generic HID LampArray devices (usage page 0x59, top-level usage 0x01; ADR-023).
//! Notes: docs/protocols/hid-lamparray.md.
//!
//! Every report is built from the device's own report descriptor ([`descriptor`]).
//! Probe: descriptor, attributes, then one request (lamp 0) and one response read per
//! lamp. Init: AutonomousMode 0. Frames: multi updates in descriptor-sized batches with
//! LampUpdateComplete on the last, or one range update for a one-colour frame. The
//! keepalive re-sends AutonomousMode 0 with a frame every 2 s. Release: AutonomousMode 1.

pub mod descriptor;

use super::io::{DESCRIPTOR_BUF, Io};
use super::{Fault, Protocol, home};
use chroma_core::{CANVAS_ASPECT, Kind, PartInfo, Rgb};
use descriptor::{FieldMap, Report, ReportKind, get_bits, put_bits, usage::*};
use std::time::{Duration, Instant};

/// Largest lamp count accepted (our own cap; the field is a u16).
pub const MAX_LAMPS: u32 = 2048;
/// AutonomousMode 0 is re-sent with the frame at least this often.
const KEEPALIVE: Duration = Duration::from_secs(2);
const FASTEST: Duration = Duration::from_millis(16);
const SLOWEST: Duration = Duration::from_secs(1);
/// Reads per lamp before a LampId mismatch refuses the device.
const ATTEMPTS: usize = 3;
/// Canvas scale of the existing keyboard layout: the Scope II NX (about 436 mm wide) is
/// 0.46 canvas widths, so one canvas width is about 948 mm and one canvas height
/// (16:9) about 533 mm.
const CANVAS_WIDTH_MM: f32 = 436.0 / 0.46;
const CANVAS_HEIGHT_MM: f32 = CANVAS_WIDTH_MM / CANVAS_ASPECT;
/// Level count used when the response report has no field for a channel.
const FULL_LEVELS: u32 = 256;

/// The LampArrayAttributesReport.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Attributes {
    pub lamp_count: u32,
    /// Bounding box width, height and depth in micrometres.
    pub size_um: [u32; 3],
    /// LampArrayKind.
    pub kind: u32,
    pub min_update_us: u32,
}

/// One programmable lamp from its LampAttributesResponseReport.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lamp {
    pub id: u16,
    pub position_um: [u32; 3],
    pub purposes: u32,
    /// Red, green, blue and intensity level counts.
    pub levels: [u32; 4],
}

pub struct LampArray {
    map: FieldMap,
    attributes: Attributes,
    /// Programmable lamps in LampId order; this is the inventory (frame) order.
    lamps: Vec<Lamp>,
    /// Lamp ids form one inclusive range, so a range update covers exactly `lamps`.
    contiguous: bool,
    last_control: Option<Instant>,
}

impl Default for LampArray {
    fn default() -> Self {
        Self::new()
    }
}

impl LampArray {
    pub fn new() -> Self {
        Self {
            map: descriptor::parse(&descriptor::REFERENCE).expect("reference descriptor"),
            attributes: Attributes::default(),
            lamps: Vec::new(),
            contiguous: false,
            last_control: None,
        }
    }

    /// Device kind from LampArrayKind. Chassis has no kind of its own in the inventory
    /// and is shown as the case/mainboard kind.
    pub fn kind(&self) -> Kind {
        match self.attributes.kind {
            1 => Kind::Keyboard,
            2 => Kind::Mouse,
            7 => Kind::Motherboard,
            11 => Kind::Headset,
            13 => Kind::Speaker,
            _ => Kind::Generic,
        }
    }

    /// Lamps the device reported, programmable or not.
    pub fn lamp_count(&self) -> u32 {
        self.attributes.lamp_count
    }

    fn set_lamps(&mut self, attributes: Attributes, lamps: Vec<Lamp>) {
        self.contiguous = lamps
            .iter()
            .enumerate()
            .all(|(i, lamp)| usize::from(lamp.id) == usize::from(lamps[0].id) + i);
        self.attributes = attributes;
        self.lamps = lamps;
    }

    fn read_feature(&self, io: &mut dyn Io, report: &Report) -> Result<Vec<u8>, Fault> {
        let mut buf = vec![0u8; self.map.feature_len.max(report.len)];
        buf[0] = report.id;
        let n = io.get_feature(&mut buf)?;
        buf.truncate(n);
        match buf.first() {
            Some(&id) if id == report.id => Ok(buf),
            Some(&id) => Err(Fault::Rejected(format!(
                "feature report {} answered as report {id}",
                report.id
            ))),
            None => Err(Fault::Rejected(format!(
                "feature report {} came back empty",
                report.id
            ))),
        }
    }

    fn read_attributes(&self, io: &mut dyn Io) -> Result<Attributes, Fault> {
        let report = &self.map.attributes;
        let buf = self.read_feature(io, report)?;
        let get = |usage| {
            value(report, &buf, usage, 0).ok_or_else(|| {
                Fault::Rejected(format!("attributes report too short for 0x{usage:02X}"))
            })
        };
        Ok(Attributes {
            lamp_count: get(LAMP_COUNT)?,
            size_um: [get(BOX_WIDTH)?, get(BOX_HEIGHT)?, get(BOX_DEPTH)?],
            kind: get(KIND)?,
            min_update_us: get(MIN_UPDATE_INTERVAL)?,
        })
    }

    fn request_lamp(&self, io: &mut dyn Io, id: u32) -> Result<(), Fault> {
        let report = &self.map.request;
        let mut buf = blank(report);
        put(report, &mut buf, LAMP_ID, 0, id);
        send(io, report, &buf)
    }

    /// Reads every lamp's attributes: one request for lamp 0, then one response per lamp
    /// (the firmware advances LampId after each), re-requesting a lamp on a mismatch.
    fn read_lamps(&self, io: &mut dyn Io, count: u32) -> Result<(Vec<Lamp>, u32), Fault> {
        let report = &self.map.response;
        self.request_lamp(io, 0)?;
        let mut lamps = Vec::new();
        let mut fixed = 0;
        for expected in 0..count {
            let mut attempt = 0;
            let buf = loop {
                let buf = self.read_feature(io, report)?;
                if value(report, &buf, LAMP_ID, 0) == Some(expected) {
                    break buf;
                }
                attempt += 1;
                if attempt >= ATTEMPTS {
                    return Err(Fault::Rejected(format!(
                        "lamp {expected} did not answer with its attributes"
                    )));
                }
                self.request_lamp(io, expected)?;
            };
            let get = |usage, default| value(report, &buf, usage, 0).unwrap_or(default);
            if get(PROGRAMMABLE, 1) == 0 {
                fixed += 1;
                continue;
            }
            let levels = [
                get(RED_LEVELS, FULL_LEVELS),
                get(GREEN_LEVELS, FULL_LEVELS),
                get(BLUE_LEVELS, FULL_LEVELS),
                get(INTENSITY_LEVELS, FULL_LEVELS),
            ];
            let used = if self.map.has_intensity() { 4 } else { 3 };
            if let Some(channel) = levels[..used].iter().position(|&l| l == 0) {
                let name = ["red", "green", "blue", "intensity"][channel];
                return Err(Fault::Rejected(format!(
                    "programmable lamp {expected} reports zero {name} levels"
                )));
            }
            lamps.push(Lamp {
                id: expected as u16,
                position_um: [get(POSITION_X, 0), get(POSITION_Y, 0), get(POSITION_Z, 0)],
                purposes: get(PURPOSES, 0),
                levels,
            });
        }
        Ok((lamps, fixed))
    }

    fn control(&mut self, io: &mut dyn Io, autonomous: u32) -> Result<(), Fault> {
        let report = &self.map.control;
        let mut buf = blank(report);
        put(report, &mut buf, AUTONOMOUS_MODE, 0, autonomous);
        let result = send(io, report, &buf);
        self.last_control = Some(Instant::now());
        result
    }

    /// Channel values for one lamp: colour scaled to its level counts, intensity full.
    fn channels(lamp: &Lamp, [r, g, b]: Rgb) -> [u32; 4] {
        [
            scale(r, lamp.levels[0]),
            scale(g, lamp.levels[1]),
            scale(b, lamp.levels[2]),
            scale(255, lamp.levels[3]),
        ]
    }

    fn summary(&self, fixed: u32) -> String {
        let [w, h, d] = self.attributes.size_um.map(|um| um / 1000);
        let m = &self.map;
        format!(
            "LampArray kind {}, {} lamps ({} fixed), box {w}x{h}x{d} mm, min interval {} us, \
             {} lamps per update, report ids {}/{}/{}/{}/{}/{}{}",
            self.attributes.kind,
            self.attributes.lamp_count,
            fixed,
            self.attributes.min_update_us,
            m.batch,
            m.attributes.id,
            m.request.id,
            m.response.id,
            m.multi.id,
            m.range.id,
            m.control.id,
            if m.has_intensity() {
                ""
            } else {
                ", no intensity"
            }
        )
    }
}

impl Protocol for LampArray {
    fn probe(&mut self, io: &mut dyn Io) -> Result<String, Fault> {
        let mut raw = vec![0u8; DESCRIPTOR_BUF];
        let n = io.report_descriptor(&mut raw)?;
        if n >= DESCRIPTOR_BUF {
            return Err(Fault::Rejected(
                "report descriptor fills the 4096-byte buffer and may be cut short".into(),
            ));
        }
        self.map = descriptor::parse(&raw[..n]).map_err(Fault::Rejected)?;
        let attributes = self.read_attributes(io)?;
        match attributes.lamp_count {
            0 => return Err(Fault::Rejected("the device reports no lamps".into())),
            count if count > MAX_LAMPS => {
                return Err(Fault::Rejected(format!(
                    "{count} lamps is more than the {MAX_LAMPS} supported"
                )));
            }
            _ => {}
        }
        let (lamps, fixed) = self.read_lamps(io, attributes.lamp_count)?;
        if lamps.is_empty() {
            return Err(Fault::Rejected("no lamp is programmable".into()));
        }
        self.set_lamps(attributes, lamps);
        Ok(self.summary(fixed))
    }

    fn assume(&mut self) -> String {
        // Dry run: the reference descriptor with eight lamps in a row.
        let lamps = (0..8u16)
            .map(|id| Lamp {
                id,
                position_um: [5_000 + 10_000 * u32::from(id), 5_000, 0],
                purposes: 2,
                levels: [256; 4],
            })
            .collect();
        let attributes = Attributes {
            lamp_count: 8,
            size_um: [80_000, 10_000, 10_000],
            kind: 0,
            min_update_us: 16_000,
        };
        self.set_lamps(attributes, lamps);
        "dry run: probe skipped; assumed the reference descriptor with 8 lamps".into()
    }

    fn parts(&self) -> Vec<PartInfo> {
        vec![layout(&self.attributes, &self.lamps, self.kind())]
    }

    fn init(&mut self, io: &mut dyn Io) -> Result<(), Fault> {
        self.control(io, 0)
    }

    fn write(&mut self, io: &mut dyn Io, frame: &[Rgb]) -> Result<(), Fault> {
        if self
            .last_control
            .is_none_or(|sent| sent.elapsed() >= KEEPALIVE)
        {
            self.control(io, 0)?;
        }
        let colours: Vec<[u32; 4]> = self
            .lamps
            .iter()
            .zip(frame)
            .map(|(lamp, &rgb)| Self::channels(lamp, rgb))
            .collect();
        let (Some(first), Some(last)) = (self.lamps.first(), self.lamps.last()) else {
            return Ok(());
        };
        let intensity = self.map.has_intensity();
        if self.contiguous && colours.windows(2).all(|w| w[0] == w[1]) {
            let report = &self.map.range;
            let mut buf = blank(report);
            put(report, &mut buf, UPDATE_FLAGS, 0, 1);
            put(report, &mut buf, LAMP_ID_START, 0, u32::from(first.id));
            put(report, &mut buf, LAMP_ID_END, 0, u32::from(last.id));
            put_colour(report, &mut buf, 0, colours[0], intensity);
            return send(io, report, &buf);
        }
        let report = &self.map.multi;
        let batch = self.map.batch;
        let chunks = self.lamps.len().div_ceil(batch);
        for (index, (lamps, colours)) in self
            .lamps
            .chunks(batch)
            .zip(colours.chunks(batch))
            .enumerate()
        {
            let mut buf = blank(report);
            put(report, &mut buf, LAMP_COUNT, 0, lamps.len() as u32);
            let complete = u32::from(index + 1 == chunks);
            put(report, &mut buf, UPDATE_FLAGS, 0, complete);
            for (slot, (lamp, &colour)) in lamps.iter().zip(colours).enumerate() {
                put(report, &mut buf, LAMP_ID, slot, u32::from(lamp.id));
                put_colour(report, &mut buf, slot, colour, intensity);
            }
            send(io, report, &buf)?;
        }
        Ok(())
    }

    fn min_interval(&self) -> Duration {
        Duration::from_micros(u64::from(self.attributes.min_update_us)).clamp(FASTEST, SLOWEST)
    }

    fn release(&mut self, io: &mut dyn Io) {
        let _ = self.control(io, 1);
    }
}

/// A zeroed report buffer with its id in byte 0.
fn blank(report: &Report) -> Vec<u8> {
    let mut buf = vec![0u8; report.len];
    buf[0] = report.id;
    buf
}

/// Reads occurrence `slot` of `usage` from a report buffer (byte 0 is the id).
fn value(report: &Report, buf: &[u8], usage: u16, slot: usize) -> Option<u32> {
    let field = report.field(usage)?;
    let offset = *field.offsets.get(slot)?;
    get_bits(buf.get(1..)?, offset, field.bit_size)
}

/// Writes occurrence `slot` of `usage`, clamped to the field's logical range. Absent
/// fields and slots are skipped.
fn put(report: &Report, buf: &mut [u8], usage: u16, slot: usize, value: u32) {
    let Some(field) = report.field(usage) else {
        return;
    };
    let Some(&offset) = field.offsets.get(slot) else {
        return;
    };
    let low = field.logical_min.max(0);
    let high = field.logical_max.max(low);
    let value = i64::from(value).clamp(low, high) as u32;
    put_bits(&mut buf[1..], offset, field.bit_size, value);
}

fn put_colour(report: &Report, buf: &mut [u8], slot: usize, colour: [u32; 4], intensity: bool) {
    put(report, buf, RED, slot, colour[0]);
    put(report, buf, GREEN, slot, colour[1]);
    put(report, buf, BLUE, slot, colour[2]);
    if intensity {
        put(report, buf, INTENSITY, slot, colour[3]);
    }
}

/// Scales an 8-bit channel to a lamp with `levels` distinct levels: sent as is from 255
/// levels up, otherwise mapped onto 0..levels-1.
pub fn scale(value: u8, levels: u32) -> u32 {
    if levels >= 255 || levels == 0 {
        u32::from(value)
    } else {
        (u32::from(value) * (levels - 1) + 127) / 255
    }
}

/// One part from the device geometry. Positions are normalised by the bounding box (x by
/// width, y by height, or by depth when the box is flat); the extent is the box in
/// millimetres at the keyboard layout's canvas scale.
fn layout(attributes: &Attributes, lamps: &[Lamp], kind: Kind) -> PartInfo {
    let [width, height, depth] = attributes.size_um;
    let (vertical, axis) = if height > 0 { (height, 1) } else { (depth, 2) };
    let norm = |position: u32, size: u32| {
        if size == 0 {
            0.5
        } else {
            (position as f32 / size as f32).clamp(0.0, 1.0)
        }
    };
    let mut points: Vec<[f32; 2]> = lamps
        .iter()
        .map(|lamp| {
            [
                norm(lamp.position_um[0], width),
                norm(lamp.position_um[axis], vertical),
            ]
        })
        .collect();
    // No usable geometry: lay the lamps out in a row.
    if points.len() > 1 && points.windows(2).all(|w| w[0] == w[1]) {
        let n = points.len() as f32;
        for (i, point) in points.iter_mut().enumerate() {
            *point = [(i as f32 + 0.5) / n, 0.5];
        }
    }
    let mm = |um: u32| um as f32 / 1000.0;
    let extent = if width == 0 && vertical == 0 {
        [0.1, 0.1]
    } else {
        [
            (mm(width) / CANVAS_WIDTH_MM).clamp(0.02, 1.0),
            (mm(vertical) / CANVAS_HEIGHT_MM).clamp(0.02, 1.0),
        ]
    };
    let root = (lamps.len().max(1) as f32).sqrt();
    let spread = [
        (0.5 * extent[0] / root).clamp(0.01, 0.2),
        (0.5 * extent[1] / root).clamp(0.02, 0.2),
    ];
    let (name, at) = match kind {
        Kind::Keyboard => ("Keyboard", [0.42, 0.79]),
        Kind::Mouse => ("Mouse", [0.76, 0.79]),
        Kind::Speaker => ("Speaker", [0.115, 0.42]),
        Kind::Headset => ("Headset", [0.88, 0.3]),
        Kind::Motherboard => ("Case", [0.88, 0.5]),
        _ => ("Lamps", [0.5, 0.5]),
    };
    PartInfo {
        key: "lamps".into(),
        name: name.into(),
        kind,
        extent,
        home: home(at),
        spread,
        points,
        adjustable: false,
    }
}

fn send(io: &mut dyn Io, report: &Report, buf: &[u8]) -> Result<(), Fault> {
    match report.kind {
        ReportKind::Feature => io.feature(buf),
        ReportKind::Output => io.write(buf),
        ReportKind::Input => Err(Fault::Rejected("cannot send an input report".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::descriptor::REFERENCE;
    use super::descriptor::tests::custom_descriptor;
    use super::*;
    use crate::devices::io::{MockIo, Sent};

    /// A lamp as the device describes it: (id, x, y, z µm, levels r g b i, programmable).
    type Spec = (u32, [u32; 3], [u32; 4], u32);

    fn lamp(id: u32) -> Spec {
        (id, [10_000 * id, 2_000, 0], [255, 255, 255, 2], 1)
    }

    fn attributes_reply(map: &FieldMap, count: u32, kind: u32, interval: u32) -> Vec<u8> {
        let r = &map.attributes;
        let mut buf = blank(r);
        put(r, &mut buf, LAMP_COUNT, 0, count);
        put(r, &mut buf, BOX_WIDTH, 0, 400_000);
        put(r, &mut buf, BOX_HEIGHT, 0, 100_000);
        put(r, &mut buf, BOX_DEPTH, 0, 30_000);
        put(r, &mut buf, KIND, 0, kind);
        put(r, &mut buf, MIN_UPDATE_INTERVAL, 0, interval);
        buf
    }

    fn response_reply(map: &FieldMap, (id, pos, levels, programmable): Spec) -> Vec<u8> {
        let r = &map.response;
        let mut buf = blank(r);
        put(r, &mut buf, LAMP_ID, 0, id);
        for (usage, v) in [POSITION_X, POSITION_Y, POSITION_Z].into_iter().zip(pos) {
            put(r, &mut buf, usage, 0, v);
        }
        for (usage, v) in [RED_LEVELS, GREEN_LEVELS, BLUE_LEVELS, INTENSITY_LEVELS]
            .into_iter()
            .zip(levels)
        {
            put(r, &mut buf, usage, 0, v);
        }
        put(r, &mut buf, PROGRAMMABLE, 0, programmable);
        put(r, &mut buf, PURPOSES, 0, 1);
        buf
    }

    fn mock(descriptor: &[u8], kind: u32, lamps: &[Spec]) -> MockIo {
        let map = descriptor::parse(descriptor).unwrap();
        let mut features = vec![attributes_reply(&map, lamps.len() as u32, kind, 5_000)];
        features.extend(lamps.iter().map(|&l| response_reply(&map, l)));
        MockIo::new()
            .with_descriptor(descriptor)
            .with_features(features)
    }

    fn probed(descriptor: &[u8], count: u32) -> (LampArray, MockIo) {
        let lamps: Vec<Spec> = (0..count).map(lamp).collect();
        let mut io = mock(descriptor, 1, &lamps);
        let mut device = LampArray::new();
        device.probe(&mut io).unwrap();
        io.sent.clear();
        (device, io)
    }

    #[test]
    fn reference_replies_match_the_header_layout() {
        // Independent of the parser: byte layout of the reference attributes report.
        let map = descriptor::parse(&REFERENCE).unwrap();
        let reply = attributes_reply(&map, 0x0102, 1, 0x1234);
        assert_eq!(reply.len(), 23);
        assert_eq!(&reply[..3], &[1, 0x02, 0x01]);
        assert_eq!(&reply[3..7], &400_000u32.to_le_bytes());
        assert_eq!(&reply[15..19], &1u32.to_le_bytes());
        assert_eq!(&reply[19..23], &0x1234u32.to_le_bytes());
    }

    #[test]
    fn probe_only_reads_plus_attribute_request_selectors() {
        let mut lamps: Vec<Spec> = (0..12).map(lamp).collect();
        lamps[5].3 = 0; // a fixed lamp is skipped
        lamps[5].2 = [0; 4]; // and its zero level counts do not matter
        let mut io = mock(&REFERENCE, 1, &lamps);
        let mut device = LampArray::new();
        let summary = device.probe(&mut io).unwrap();
        assert!(summary.contains("12 lamps (1 fixed)"), "{summary}");
        assert!(io.writes().is_empty(), "no output reports");
        // Exactly one set_feature: the request for lamp 0 (report 2, LampId 0).
        assert_eq!(io.feature_reports(), vec![&[2u8, 0, 0][..]]);
        let reads: Vec<u8> = io
            .sent
            .iter()
            .filter_map(|s| match s {
                Sent::GetFeature(id) => Some(*id),
                _ => None,
            })
            .collect();
        let mut expected = vec![1u8];
        expected.extend([3u8; 12]);
        assert_eq!(reads, expected);
        assert_eq!(
            io.sent[1],
            Sent::Feature(vec![2, 0, 0]),
            "request before responses"
        );
        assert_eq!(device.lamps.len(), 11);
        assert!(device.lamps.iter().all(|l| l.id != 5));
        assert!(!device.contiguous);
        assert_eq!(device.kind(), Kind::Keyboard);
        assert_eq!(device.min_interval(), FASTEST, "5 ms is clamped to 16 ms");
    }

    #[test]
    fn probe_re_requests_a_lamp_on_a_lamp_id_mismatch() {
        let map = descriptor::parse(&REFERENCE).unwrap();
        let mut io = mock(&REFERENCE, 2, &[lamp(0), lamp(1)]);
        // Lamp 1's slot answers for lamp 0 first (another reader moved the cursor).
        io.features.insert(2, response_reply(&map, lamp(0)));
        let mut device = LampArray::new();
        device.probe(&mut io).unwrap();
        assert_eq!(
            io.feature_reports(),
            vec![&[2u8, 0, 0][..], &[2u8, 1, 0][..]]
        );
        assert_eq!(device.lamps.len(), 2);
        assert_eq!(device.kind(), Kind::Mouse);

        // Persistent mismatches refuse the device.
        let mut io = mock(&REFERENCE, 2, &[lamp(0), lamp(0), lamp(0), lamp(0)]);
        io.features[0] = attributes_reply(&map, 2, 2, 0);
        let error = LampArray::new().probe(&mut io).unwrap_err();
        assert!(matches!(error, Fault::Rejected(ref why) if why.contains("lamp 1")));
    }

    #[test]
    fn zero_and_too_many_lamps_are_rejected() {
        let map = descriptor::parse(&REFERENCE).unwrap();
        for count in [0, 5000] {
            let mut io = MockIo::new()
                .with_descriptor(&REFERENCE)
                .with_features([attributes_reply(&map, count, 1, 0)]);
            let error = LampArray::new().probe(&mut io).unwrap_err();
            assert!(matches!(error, Fault::Rejected(_)), "{count}: {error:?}");
            assert!(io.feature_reports().is_empty(), "{count}: nothing sent");
        }
        // 2048 is the cap itself: accepted.
        let (device, _) = probed(&REFERENCE, 2048);
        assert_eq!(device.lamps.len(), 2048);
    }

    #[test]
    fn bad_devices_are_refused() {
        // Programmable lamp with a zero level count.
        let mut zero = lamp(1);
        zero.2 = [255, 0, 255, 1];
        let mut io = mock(&REFERENCE, 1, &[lamp(0), zero]);
        let error = LampArray::new().probe(&mut io).unwrap_err();
        assert!(matches!(error, Fault::Rejected(ref why) if why.contains("green")));
        // Only fixed lamps.
        let mut fixed = lamp(0);
        fixed.3 = 0;
        let mut io = mock(&REFERENCE, 1, &[fixed]);
        assert!(LampArray::new().probe(&mut io).is_err());
        // Missing descriptor, missing usages, suspiciously full buffer.
        let mut io = MockIo::new();
        assert!(LampArray::new().probe(&mut io).is_err());
        let mut io = MockIo::new().with_descriptor(&REFERENCE[..200]);
        assert!(matches!(
            LampArray::new().probe(&mut io),
            Err(Fault::Rejected(_))
        ));
        let mut io = MockIo::new().with_descriptor(&[0u8; DESCRIPTOR_BUF]);
        assert!(matches!(
            LampArray::new().probe(&mut io),
            Err(Fault::Rejected(ref why)) if why.contains("4096")
        ));
        // A reply carrying another report id.
        let mut io = MockIo::new()
            .with_descriptor(&REFERENCE)
            .with_features([vec![9u8; 23]]);
        assert!(LampArray::new().probe(&mut io).is_err());
    }

    #[test]
    fn init_sends_autonomous_mode_0_and_release_sends_1() {
        let (mut device, mut io) = probed(&REFERENCE, 4);
        device.init(&mut io).unwrap();
        assert_eq!(io.feature_reports(), vec![&[6u8, 0][..]]);
        io.sent.clear();
        device.release(&mut io);
        assert_eq!(io.feature_reports(), vec![&[6u8, 1][..]]);
        assert!(io.writes().is_empty());
    }

    #[test]
    fn frames_are_chunked_with_complete_on_the_last_report_only() {
        let (mut device, mut io) = probed(&REFERENCE, 20);
        device.init(&mut io).unwrap();
        io.sent.clear();
        let frame: Vec<Rgb> = (0..20u8).map(|i| [i, 100 + i, 200 - i]).collect();
        device.write(&mut io, &frame).unwrap();
        let reports = io.feature_reports();
        assert_eq!(reports.len(), 3, "8 + 8 + 4 lamps, no keepalive yet");
        for (index, report) in reports.iter().enumerate() {
            assert_eq!(report.len(), 51);
            assert_eq!(report[0], 4);
            let count = if index == 2 { 4 } else { 8 };
            assert_eq!(report[1], count, "LampCount");
            assert_eq!(report[2], u8::from(index == 2), "LampUpdateComplete");
            for slot in 0..8 {
                let id = u16::from_le_bytes([report[3 + 2 * slot], report[4 + 2 * slot]]);
                let rgbi = &report[19 + 4 * slot..23 + 4 * slot];
                if slot < usize::from(count) {
                    let lamp = (index * 8 + slot) as u8;
                    assert_eq!(id, u16::from(lamp));
                    assert_eq!(
                        rgbi,
                        &[lamp, 100 + lamp, 200 - lamp, 1],
                        "two intensity levels"
                    );
                } else {
                    assert_eq!((id, rgbi), (0, &[0u8; 4][..]), "unused slot");
                }
            }
        }
    }

    #[test]
    fn a_one_colour_frame_is_one_range_update() {
        let (mut device, mut io) = probed(&REFERENCE, 20);
        device.init(&mut io).unwrap();
        io.sent.clear();
        device.write(&mut io, &[[10, 20, 30]; 20]).unwrap();
        // Flags complete, LampIdStart 0, LampIdEnd 19, RGB, intensity max (2 levels -> 1).
        assert_eq!(
            io.feature_reports(),
            vec![&[5u8, 1, 0, 0, 19, 0, 10, 20, 30, 1][..]]
        );
    }

    #[test]
    fn non_contiguous_lamps_never_use_a_range_update() {
        let mut lamps: Vec<Spec> = (0..4).map(lamp).collect();
        lamps[1].3 = 0;
        let mut io = mock(&REFERENCE, 1, &lamps);
        let mut device = LampArray::new();
        device.probe(&mut io).unwrap();
        device.init(&mut io).unwrap();
        io.sent.clear();
        device.write(&mut io, &[[1, 1, 1]; 3]).unwrap();
        let reports = io.feature_reports();
        assert_eq!(reports.len(), 1);
        assert_eq!(reports[0][0], 4, "multi update");
        assert_eq!(&reports[0][3..9], &[0, 0, 2, 0, 3, 0], "lamp 1 skipped");
    }

    #[test]
    fn keepalive_resends_autonomous_mode_0_with_the_frame() {
        let (mut device, mut io) = probed(&REFERENCE, 2);
        // No init yet: the first frame carries AutonomousMode 0 first.
        device.write(&mut io, &[[1, 2, 3], [4, 5, 6]]).unwrap();
        let reports = io.feature_reports();
        assert_eq!(reports[0], &[6u8, 0][..]);
        assert_eq!(reports.len(), 2);
        io.sent.clear();
        device.write(&mut io, &[[1, 2, 3], [4, 5, 6]]).unwrap();
        assert_eq!(io.feature_reports().len(), 1, "within 2 s: frame only");
        io.sent.clear();
        device.last_control = Instant::now().checked_sub(KEEPALIVE);
        device.write(&mut io, &[[1, 2, 3], [4, 5, 6]]).unwrap();
        let reports = io.feature_reports();
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0], &[6u8, 0][..]);
        assert_eq!(reports[1][0], 4);
    }

    #[test]
    fn channels_scale_to_level_counts_and_intensity_is_optional() {
        assert_eq!(scale(255, 256), 255);
        assert_eq!(scale(200, 255), 200);
        assert_eq!(scale(255, 16), 15);
        assert_eq!(scale(128, 16), 8);
        assert_eq!(scale(0, 16), 0);
        assert_eq!(scale(127, 2), 0);
        assert_eq!(scale(128, 2), 1);

        // Custom descriptor: 16 lamps per report, other ids, no intensity channel.
        let ids = [0x21, 0x22, 0x23, 0x30, 0x31, 0x40];
        let descriptor = custom_descriptor(ids, 16, false);
        let mut lamps: Vec<Spec> = (0..20).map(lamp).collect();
        lamps[0].2 = [16, 16, 2, 0]; // intensity levels are irrelevant without the channel
        let mut io = mock(&descriptor, 13, &lamps);
        let mut device = LampArray::new();
        let summary = device.probe(&mut io).unwrap();
        assert!(summary.contains("no intensity"), "{summary}");
        assert_eq!(device.kind(), Kind::Speaker);
        device.init(&mut io).unwrap();
        // 1-bit control field in a one-byte report.
        assert_eq!(io.feature_reports().last().unwrap(), &&[0x40u8, 0][..]);
        io.sent.clear();
        let mut frame = vec![[255u8, 128, 200]; 20];
        frame[1] = [0, 0, 0];
        device.write(&mut io, &frame).unwrap();
        let reports = io.feature_reports();
        assert_eq!(reports.len(), 2, "16 + 4");
        let first = reports[0];
        assert_eq!(first.len(), 83);
        assert_eq!(&first[..3], &[0x30, 16, 0]);
        assert_eq!(reports[1][1..3], [4, 1]);
        // Lamp 0: 16/16/2 levels -> 15, 8, 1. Lamp 2: as is.
        let channels = 3 + 32;
        assert_eq!(&first[channels..channels + 3], &[15, 8, 1]);
        assert_eq!(&first[channels + 6..channels + 9], &[255, 128, 200]);
    }

    #[test]
    fn layout_follows_the_device_geometry() {
        let (device, _) = probed(&REFERENCE, 5);
        let part = &device.parts()[0];
        assert_eq!(part.kind, Kind::Keyboard);
        assert_eq!(part.points.len(), 5);
        // Box 400 x 100 mm; lamp n at x = 10n mm, y = 2 mm.
        assert_eq!(part.points[3], [0.075, 0.02]);
        assert!((part.extent[0] - 400.0 / CANVAS_WIDTH_MM).abs() < 1e-6);
        assert!((part.extent[1] - 100.0 / CANVAS_HEIGHT_MM).abs() < 1e-6);
        // The keyboard scale: a 436 mm board is 0.46 canvas widths.
        assert!((436.0 / CANVAS_WIDTH_MM - 0.46).abs() < 1e-6);
        assert!(part.spread.iter().all(|v| *v > 0.0 && *v < 0.5));
        assert!(
            part.points
                .iter()
                .flatten()
                .all(|v| (0.0..=1.0).contains(v))
        );

        // No geometry at all: a row, and a default size.
        let attributes = Attributes {
            lamp_count: 3,
            ..Attributes::default()
        };
        let lamps: Vec<Lamp> = (0..3)
            .map(|id| Lamp {
                id,
                position_um: [0; 3],
                purposes: 0,
                levels: [256; 4],
            })
            .collect();
        let part = layout(&attributes, &lamps, Kind::Generic);
        assert_eq!(part.points[1], [0.5, 0.5]);
        assert!(part.points[0][0] < part.points[2][0]);
        assert_eq!(part.extent, [0.1, 0.1]);

        let mut kinds = LampArray::new();
        for (raw, kind) in [
            (1, Kind::Keyboard),
            (2, Kind::Mouse),
            (7, Kind::Motherboard),
            (11, Kind::Headset),
            (13, Kind::Speaker),
            (0, Kind::Generic),
            (5, Kind::Generic),
            (99, Kind::Generic),
        ] {
            kinds.attributes.kind = raw;
            assert_eq!(kinds.kind(), kind, "{raw}");
        }
    }

    #[test]
    fn dry_run_assumes_a_reference_row() {
        let mut device = LampArray::new();
        device.assume();
        assert_eq!(device.parts()[0].points.len(), 8);
        let mut io = MockIo::new();
        device.init(&mut io).unwrap();
        device.write(&mut io, &[[1, 2, 3]; 8]).unwrap();
        assert_eq!(
            io.feature_reports(),
            vec![&[6u8, 0][..], &[5u8, 1, 0, 0, 7, 0, 1, 2, 3, 255][..]]
        );
    }
}
