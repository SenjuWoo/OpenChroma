//! Logitech HID++ 2.0 colour LED effects (feature 0x8070): the verified G560 speakers
//! with a fixed zone map, and experimental wired devices (ADR-024) whose feature index,
//! zones and fixed-colour effect index are read from the device. Notes:
//! docs/protocols/logitech-g560.md and docs/protocols/experimental-candidates.md
//! section 3.

use super::io::{Blocks, Io, await_reply, drain};
use super::{Fault, PartSpec, Protocol, vertical_points};
use chroma_core::{Kind, PartInfo, Rgb};
use std::thread;
use std::time::{Duration, Instant};

/// HID++ long report id (20 bytes including the id).
const LONG: u8 = 0x11;
const SHORT: u8 = 0x10;
const LONG_LEN: usize = 20;
/// Device index for a directly attached (not receiver-paired) device.
const DEVICE: u8 = 0xff;
/// Software id used for our requests (low nibble of the function byte). The lighting
/// packets keep the reference value 0xE; queries use 0xD so their replies are ours.
const QUERY_SW_ID: u8 = 0x0d;
/// Root feature (always index 0): function 0 getFeature, function 1 getProtocolVersion.
const ROOT: u8 = 0x00;
const GET_FEATURE: u8 = 0x00;
const GET_PROTOCOL_VERSION: u8 = 0x10;
const HIDPP20_ERROR: u8 = 0xff;
const HIDPP10_ERROR: u8 = 0x8f;
/// Color LED effects feature id; the probe rejects firmware that lists it elsewhere.
const COLOR_LED_EFFECTS: u16 = 0x8070;
/// Firmware needs this gap between two lighting packets.
const PACKET_GAP: Duration = Duration::from_millis(15);
const REPLY_TIMEOUT: Duration = Duration::from_millis(500);

pub struct SpeakerLayout {
    /// Parts in inventory order; their points concatenated give the frame order.
    pub parts: [PartSpec; 2],
    /// Wire zone for each inventory LED.
    pub zones: [u8; 4],
    /// HID++ feature index of the lighting feature and the function/software-id byte
    /// of its set-zone-effect call.
    pub feature_index: u8,
    pub function: u8,
}

/// Each satellite: a front-facing light (lower) and a rear, wall-facing light (upper).
const SATELLITE: [[f32; 2]; 2] = [[0.5, 0.72], [0.5, 0.28]];

pub static G560: SpeakerLayout = SpeakerLayout {
    parts: [
        PartSpec {
            key: "left",
            name: "Left speaker",
            kind: Kind::Speaker,
            home: [0.115, 0.42],
            extent: [0.09, 0.26],
            spread: [0.15, 0.19],
            points: &SATELLITE,
        },
        PartSpec {
            key: "right",
            name: "Right speaker",
            kind: Kind::Speaker,
            home: [0.77, 0.42],
            extent: [0.09, 0.26],
            spread: [0.15, 0.19],
            points: &SATELLITE,
        },
    ],
    // Inventory: left-front, left-rear, right-front, right-rear.
    // Wire zones: 0 left-front, 1 right-front, 2 left-rear, 3 right-rear (owner confirmed
    // the mapping visually in live bring-up, 2026-12-16).
    zones: [0, 2, 1, 3],
    feature_index: 0x04,
    function: 0x3e,
};

pub struct Speakers {
    layout: &'static SpeakerLayout,
    last_packet: Option<Instant>,
    zones: Blocks,
    protocol: Option<(u8, u8)>,
}

impl Speakers {
    pub fn new(layout: &'static SpeakerLayout) -> Self {
        Self {
            layout,
            last_packet: None,
            zones: Blocks::default(),
            protocol: None,
        }
    }

    fn probe_with_mark(&mut self, io: &mut dyn Io, mark: u8) -> Result<String, Fault> {
        let version = hidpp2_version(io, mark)?;
        self.protocol = Some(version);
        // Informational: where the device lists the colour LED effects feature.
        io.write(&get_feature_request(COLOR_LED_EFFECTS))?;
        let lookup = super::io::await_reply(io, REPLY_TIMEOUT, parse_get_feature)?;
        let feature = match lookup {
            Some(Ok(0)) => {
                return Err(Fault::Rejected(
                    "device does not list the colour LED effects feature".into(),
                ));
            }
            Some(Ok(index)) if index != self.layout.feature_index => {
                // Lighting packets are addressed by index; never send them to another feature.
                return Err(Fault::Rejected(format!(
                    "colour LED effects at index {index}, expected {}",
                    self.layout.feature_index
                )));
            }
            Some(Ok(index)) => format!("0x8070 at index {index}"),
            Some(Err(code)) => format!("0x8070 lookup error {code}"),
            None => "0x8070 lookup unanswered".to_owned(),
        };
        Ok(format!(
            "HID++ {}.{}; {feature}; lighting uses index {}",
            version.0, version.1, self.layout.feature_index
        ))
    }
}

/// Drains queued input, pings with `mark` and returns the HID++ protocol version, or a
/// rejection for no reply, an error reply or a HID++ 1.0 device.
fn hidpp2_version(io: &mut dyn Io, mark: u8) -> Result<(u8, u8), Fault> {
    let mut buf = [0u8; 64];
    drain(io, &mut buf)?;
    io.write(&ping_request(mark))?;
    let version = await_reply(io, REPLY_TIMEOUT, |reply| parse_ping(reply, mark))?
        .ok_or_else(|| Fault::Rejected("no HID++ reply to the protocol ping".into()))??;
    if version.0 < 2 {
        return Err(Fault::Rejected(format!(
            "HID++ {}.{} device, expected 2.0 or later",
            version.0, version.1
        )));
    }
    Ok(version)
}

/// A ping byte that differs between probes.
fn fresh_mark() -> u8 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0x5a, |d| d.subsec_nanos() as u8)
}

impl Protocol for Speakers {
    fn probe(&mut self, io: &mut dyn Io) -> Result<String, Fault> {
        self.probe_with_mark(io, fresh_mark())
    }

    fn assume(&mut self) -> String {
        "dry run: probe skipped".into()
    }

    fn parts(&self) -> Vec<PartInfo> {
        self.layout.parts.iter().map(PartSpec::info).collect()
    }

    fn init(&mut self, _io: &mut dyn Io) -> Result<(), Fault> {
        // Every zone packet carries a complete fixed-colour effect; no mode switch.
        self.zones.forget();
        Ok(())
    }

    fn write(&mut self, io: &mut dyn Io, frame: &[Rgb]) -> Result<(), Fault> {
        for (zone, color) in wire_order(&self.layout.zones, frame) {
            if !self.zones.due(zone.into(), &[color], Instant::now()) {
                continue;
            }
            if let Some(last) = self.last_packet {
                let gap = PACKET_GAP.saturating_sub(last.elapsed());
                if !gap.is_zero() {
                    thread::sleep(gap);
                }
            }
            let packet = zone_packet(self.layout.feature_index, self.layout.function, zone, color);
            let now = Instant::now();
            let result = io.write(&packet);
            self.last_packet = Some(Instant::now());
            result?;
            self.zones.sent(zone.into(), &[color], now);
        }
        Ok(())
    }

    fn min_interval(&self) -> Duration {
        // Four packets 15 ms apart, plus margin.
        Duration::from_millis(64)
    }

    fn firmware(&self) -> Option<String> {
        self.protocol
            .map(|(major, minor)| format!("HID++ {major}.{minor}"))
    }
}

/// Pairs each wire zone (ascending) with its colour from an inventory-order frame.
pub fn wire_order(zones: &[u8; 4], frame: &[Rgb]) -> Vec<(u8, Rgb)> {
    let mut out: Vec<(u8, Rgb)> = zones
        .iter()
        .zip(frame)
        .map(|(&zone, &color)| (zone, color))
        .collect();
    out.sort_by_key(|&(zone, _)| zone);
    out
}

/// Set-zone-effect: fixed colour (effect 1) on one zone; trailing 0x02 per reference.
pub fn zone_packet(feature: u8, function: u8, zone: u8, color: Rgb) -> [u8; LONG_LEN] {
    effect_packet(feature, function, zone, 0x01, color)
}

/// 0x8070 setZoneEffect `(zone, effect index, params[10], persistence)`: fixed-colour
/// params R, G, B and the ramp byte 2 (no ramp); persistence (payload byte 12, report
/// byte 16) is 0, RAM only.
pub fn effect_packet(
    feature: u8,
    function: u8,
    zone: u8,
    effect: u8,
    color: Rgb,
) -> [u8; LONG_LEN] {
    let mut report = [0; LONG_LEN];
    report[..10].copy_from_slice(&[
        LONG, DEVICE, feature, function, zone, effect, color[0], color[1], color[2], 0x02,
    ]);
    report[PERSISTENCE] = VOLATILE;
    report
}

/// Report byte of the 0x8070 setZoneEffect persistence argument (payload byte 12).
const PERSISTENCE: usize = 4 + 12;
const VOLATILE: u8 = 0x00;

// ---------------------------------------------------------------------------------
// Experimental wired devices: 0x8070 found and read at runtime (ADR-024)

/// 0x8070 functions this driver calls: getInfo, getZoneInfo, getZoneEffectInfo (reads)
/// and setZoneEffect with persistence 0.
const FN_GET_INFO: u8 = 0x00;
const FN_GET_ZONE_INFO: u8 = 0x10;
const FN_GET_ZONE_EFFECT_INFO: u8 = 0x20;
const FN_SET_ZONE_EFFECT: u8 = 0x30;
/// Software id of the lighting packets (as the G560).
const LIGHT_SW_ID: u8 = 0x0e;
/// Effect id of the fixed (static) colour effect.
const FIXED_COLOR: u16 = 0x0001;
/// Sanity bounds for what the device reports.
const MAX_ZONES: u8 = 16;
const MAX_EFFECTS: u8 = 32;

/// Static part of an experimental 0x8070 device; the zone count comes from the device.
pub struct ColorLedLayout {
    /// Points are generated, one per driven zone, along the long side of the part.
    pub part: PartSpec,
}

pub const ZONES_MOUSE: PartSpec = PartSpec {
    key: "mouse",
    name: "Mouse",
    kind: Kind::Mouse,
    home: [0.76, 0.79],
    extent: [0.075, 0.21],
    spread: [0.041, 0.07],
    points: &[],
};

pub const ZONES_KEYBOARD: PartSpec = PartSpec {
    key: "keys",
    name: "Keyboard",
    kind: Kind::Keyboard,
    home: [0.42, 0.79],
    extent: [0.46, 0.21],
    spread: [0.025, 0.05],
    points: &[],
};

/// HID++ 2.0 device driven through 0x8070 setZoneEffect with persistence 0.
pub struct ColorLed {
    layout: &'static ColorLedLayout,
    /// Feature index of 0x8070, learned by the probe; `None` in a dry run.
    feature_index: Option<u8>,
    /// Driven zones in inventory order: (zone index, index of its fixed-colour effect).
    zones: Vec<(u8, u8)>,
    protocol: Option<(u8, u8)>,
    last_packet: Option<Instant>,
}

impl ColorLed {
    pub fn new(layout: &'static ColorLedLayout) -> Self {
        Self {
            layout,
            feature_index: None,
            zones: vec![(0, 0)],
            protocol: None,
            last_packet: None,
        }
    }

    pub(crate) fn probe_with_mark(&mut self, io: &mut dyn Io, mark: u8) -> Result<String, Fault> {
        let version = hidpp2_version(io, mark)?;
        io.write(&get_feature_request(COLOR_LED_EFFECTS))?;
        let index = match await_reply(io, REPLY_TIMEOUT, parse_get_feature)? {
            Some(Ok(0)) => {
                return Err(Fault::Rejected(
                    "device does not list the colour LED effects feature".into(),
                ));
            }
            Some(Ok(index)) => index,
            Some(Err(code)) => {
                return Err(Fault::Rejected(format!(
                    "HID++ error 0x{code:02x} to the 0x8070 lookup"
                )));
            }
            None => return Err(Fault::Rejected("0x8070 lookup unanswered".into())),
        };
        let info = query(io, index, FN_GET_INFO, &[])?;
        let count = info[0];
        if count == 0 || count > MAX_ZONES {
            return Err(Fault::Rejected(format!("implausible zone count {count}")));
        }
        let mut zones = Vec::new();
        for zone in 0..count {
            let zone_info = query(io, index, FN_GET_ZONE_INFO, &[zone])?;
            if zone_info[0] != zone {
                return Err(Fault::Rejected(format!(
                    "zone {zone} answered for another zone"
                )));
            }
            for effect in 0..zone_info[3].min(MAX_EFFECTS) {
                let effect_info = query(io, index, FN_GET_ZONE_EFFECT_INFO, &[zone, effect])?;
                if effect_info[..2] != [zone, effect] {
                    return Err(Fault::Rejected(format!(
                        "effect {effect} of zone {zone} answered for another one"
                    )));
                }
                if u16::from_be_bytes([effect_info[2], effect_info[3]]) == FIXED_COLOR {
                    zones.push((zone, effect));
                    break;
                }
            }
        }
        if zones.is_empty() {
            return Err(Fault::Rejected(
                "no zone offers the fixed-colour effect".into(),
            ));
        }
        self.protocol = Some(version);
        self.feature_index = Some(index);
        self.zones = zones;
        Ok(format!(
            "HID++ {}.{}; 0x8070 at index {index}; {count} zone(s), {} with fixed colour",
            version.0,
            version.1,
            self.zones.len()
        ))
    }
}

impl Protocol for ColorLed {
    fn probe(&mut self, io: &mut dyn Io) -> Result<String, Fault> {
        self.probe_with_mark(io, fresh_mark())
    }

    fn assume(&mut self) -> String {
        self.feature_index = None;
        self.zones = vec![(0, 0)];
        "dry run: probe skipped; one zone assumed, the feature index is only learned from \
         the device, so no lighting packet is formatted"
            .into()
    }

    fn parts(&self) -> Vec<PartInfo> {
        let part = &self.layout.part;
        let points = vertical_points(self.zones.len());
        let points = if part.extent[0] > part.extent[1] {
            points.into_iter().map(|[x, y]| [y, x]).collect()
        } else {
            points
        };
        vec![PartInfo {
            points,
            ..part.info()
        }]
    }

    fn init(&mut self, _io: &mut dyn Io) -> Result<(), Fault> {
        // Every zone packet carries a complete volatile fixed-colour effect; no claim and
        // no mode switch.
        Ok(())
    }

    fn write(&mut self, io: &mut dyn Io, frame: &[Rgb]) -> Result<(), Fault> {
        let Some(index) = self.feature_index else {
            return Ok(());
        };
        for (&(zone, effect), &color) in self.zones.iter().zip(frame) {
            if let Some(last) = self.last_packet {
                let gap = PACKET_GAP.saturating_sub(last.elapsed());
                if !gap.is_zero() {
                    thread::sleep(gap);
                }
            }
            let function = FN_SET_ZONE_EFFECT | LIGHT_SW_ID;
            let result = io.write(&effect_packet(index, function, zone, effect, color));
            self.last_packet = Some(Instant::now());
            result?;
        }
        Ok(())
    }

    fn min_interval(&self) -> Duration {
        // One packet per zone, 15 ms apart, plus margin.
        Duration::from_millis(16 * (self.zones.len() as u64 + 1)).max(Duration::from_millis(32))
    }

    fn firmware(&self) -> Option<String> {
        self.protocol
            .map(|(major, minor)| format!("HID++ {major}.{minor}"))
    }
}

/// Sends a read-only call of feature `index` and returns the 16 parameter bytes of its
/// reply; an error reply or silence is a rejection.
fn query(io: &mut dyn Io, index: u8, function: u8, params: &[u8]) -> Result<[u8; 16], Fault> {
    let function = function | QUERY_SW_ID;
    let mut report = [0; LONG_LEN];
    report[..4].copy_from_slice(&[LONG, DEVICE, index, function]);
    report[4..4 + params.len()].copy_from_slice(params);
    io.write(&report)?;
    await_reply(io, REPLY_TIMEOUT, |reply| {
        parse_feature_reply(reply, index, function)
    })?
    .ok_or_else(|| Fault::Rejected(format!("call 0x{function:02x} unanswered")))?
    .map_err(|code| Fault::Rejected(format!("HID++ error 0x{code:02x} to call 0x{function:02x}")))
}

/// `None` for unrelated traffic, the parameter bytes of our reply, or the error code.
pub fn parse_feature_reply(reply: &[u8], index: u8, function: u8) -> Option<Result<[u8; 16], u8>> {
    if reply.len() < 6 || reply[0] != LONG || reply[1] != DEVICE {
        return None;
    }
    if reply[2] == index && reply[3] == function && reply.len() >= LONG_LEN {
        let mut params = [0; 16];
        params.copy_from_slice(&reply[4..LONG_LEN]);
        return Some(Ok(params));
    }
    if reply[2] == HIDPP20_ERROR && reply[3] == index && reply[4] == function {
        return Some(Err(reply[5]));
    }
    None
}

/// Why an output report may not be sent, or `None` when it is on the allow-list of
/// docs/protocols/experimental-candidates.md 3.1. `features` maps feature indexes to
/// feature ids as the device reported them; index 0 is the root. Allowed: root fn0 and
/// fn1; 0x8070 reads (fn0-2, 4, 6, 7, 9, 12, 14), fn8 and fn3 with persistence 0.
/// Everything else (0x8070 fn3 with persistence 1 or 2, fn5, fn10, fn11, fn13, fn15,
/// any 0x8071 write, onboard profiles, DFU, reset, pairing, HID++ 1.0 registers) is
/// refused.
#[cfg(test)]
pub(crate) fn forbidden(report: &[u8], features: &[(u8, u16)]) -> Option<String> {
    if report.len() != LONG_LEN || report[0] != LONG || report[1] != DEVICE {
        return Some("not a HID++ 2.0 long report to device 0xFF".into());
    }
    let function = report[3] >> 4;
    let feature = if report[2] == ROOT {
        0x0000
    } else {
        match features.iter().find(|(index, _)| *index == report[2]) {
            Some(&(_, id)) => id,
            None => return Some(format!("unknown feature index {}", report[2])),
        }
    };
    match (feature, function) {
        (0x0000, 0 | 1) => None,
        (COLOR_LED_EFFECTS, 0 | 1 | 2 | 4 | 6 | 7 | 8 | 9 | 12 | 14) => None,
        (COLOR_LED_EFFECTS, 3) if report[PERSISTENCE] == VOLATILE => None,
        (COLOR_LED_EFFECTS, 3) => Some(format!(
            "setZoneEffect with persistence {}",
            report[PERSISTENCE]
        )),
        (id, function) => Some(format!(
            "feature 0x{id:04x} function {function} is not allowed"
        )),
    }
}

/// Root.getProtocolVersion with a ping byte echoed back by HID++ 2.0 devices.
pub fn ping_request(mark: u8) -> [u8; LONG_LEN] {
    let mut report = [0; LONG_LEN];
    report[..7].copy_from_slice(&[
        LONG,
        DEVICE,
        ROOT,
        GET_PROTOCOL_VERSION | QUERY_SW_ID,
        0,
        0,
        mark,
    ]);
    report
}

/// Root.getFeature(feature id).
pub fn get_feature_request(feature: u16) -> [u8; LONG_LEN] {
    let mut report = [0; LONG_LEN];
    let [hi, lo] = feature.to_be_bytes();
    report[..6].copy_from_slice(&[LONG, DEVICE, ROOT, GET_FEATURE | QUERY_SW_ID, hi, lo]);
    report
}

/// `None` for unrelated traffic, otherwise the protocol version or a rejection.
pub fn parse_ping(reply: &[u8], mark: u8) -> Option<Result<(u8, u8), Fault>> {
    if reply.len() < 7 || !matches!(reply[0], LONG | SHORT) || reply[1] != DEVICE {
        return None;
    }
    let function = GET_PROTOCOL_VERSION | QUERY_SW_ID;
    if reply[2] == ROOT && reply[3] == function && reply[6] == mark {
        return Some(Ok((reply[4], reply[5])));
    }
    if reply[2] == HIDPP20_ERROR && reply[3] == ROOT && reply[4] == function {
        return Some(Err(Fault::Rejected(format!(
            "HID++ error 0x{:02x} to the protocol ping",
            reply[5]
        ))));
    }
    if reply[2] == HIDPP10_ERROR && reply[3] == ROOT && reply[4] == function {
        return Some(Err(Fault::Rejected(
            "HID++ 1.0 device, expected 2.0 or later".into(),
        )));
    }
    None
}

/// `None` for unrelated traffic, `Ok(index)` (0 = absent) or `Err(error code)`.
pub fn parse_get_feature(reply: &[u8]) -> Option<Result<u8, u8>> {
    if reply.len() < 6 || reply[0] != LONG || reply[1] != DEVICE {
        return None;
    }
    let function = GET_FEATURE | QUERY_SW_ID;
    if reply[2] == ROOT && reply[3] == function {
        return Some(Ok(reply[4]));
    }
    if reply[2] == HIDPP20_ERROR && reply[3] == ROOT && reply[4] == function {
        return Some(Err(reply[5]));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::io::MockIo;

    fn reply(bytes: &[u8]) -> Vec<u8> {
        let mut out = vec![0; LONG_LEN];
        out[..bytes.len()].copy_from_slice(bytes);
        out
    }

    #[test]
    fn zone_packet_matches_reference_bytes() {
        let packet = zone_packet(0x04, 0x3e, 2, [1, 2, 3]);
        assert_eq!(&packet[..10], &[0x11, 0xff, 4, 0x3e, 2, 1, 1, 2, 3, 2]);
        assert!(packet[10..].iter().all(|&b| b == 0));
        assert_eq!(packet.len(), 20);
    }

    #[test]
    fn speakers_send_only_zones_that_changed() {
        let mut speakers = Speakers::new(&G560);
        let mut io = MockIo::new();
        let mut frame = [[1, 1, 1], [2, 2, 2], [3, 3, 3], [4, 4, 4]];
        speakers.write(&mut io, &frame).unwrap();
        assert_eq!(io.writes().len(), 4);
        io.clear();
        frame[1] = [9, 9, 9];
        speakers.write(&mut io, &frame).unwrap();
        // Inventory light 1 (left rear) is wire zone 2.
        assert_eq!(io.writes(), [&zone_packet(4, 0x3e, 2, [9, 9, 9])[..]]);
        io.clear();
        speakers.init(&mut io).unwrap();
        speakers.write(&mut io, &frame).unwrap();
        assert_eq!(io.writes().len(), 4, "everything after a resume");
    }

    #[test]
    fn frame_is_reordered_from_inventory_to_wire_zones() {
        // Inventory: left-front, left-rear, right-front, right-rear.
        let frame = [[10, 0, 0], [20, 0, 0], [30, 0, 0], [40, 0, 0]];
        let mut speakers = Speakers::new(&G560);
        let mut io = MockIo::new();
        speakers.write(&mut io, &frame).unwrap();
        let sent: Vec<(u8, u8)> = io.writes().iter().map(|p| (p[4], p[6])).collect();
        // zone 0 left-front, 1 right-front, 2 left-rear, 3 right-rear
        assert_eq!(sent, vec![(0, 10), (1, 30), (2, 20), (3, 40)]);
    }

    #[test]
    fn layout_puts_front_lights_low_and_satellites_apart() {
        let parts = Speakers::new(&G560).parts();
        assert!(parts[0].home.x < 0.5 && parts[1].home.x > 0.5);
        for part in &parts {
            assert_eq!(part.points.len(), 2);
            assert!(part.points[0][1] > part.points[1][1], "front below rear");
        }
    }

    #[test]
    fn probe_accepts_matching_ping_reply() {
        let ping = ping_request(0x42);
        assert_eq!(&ping[..7], &[0x11, 0xff, 0x00, 0x1d, 0, 0, 0x42]);
        let mut io = MockIo::new()
            .with_reads([reply(&[0x11, 0xff, 0x04, 0x00, 9, 9, 9])]) // stale, drained
            .with_replies([
                vec![
                    reply(&[0x11, 0xff, 0x04, 0x00, 1, 2, 3]), // unrelated notification
                    reply(&[0x11, 0xff, 0x00, 0x1d, 4, 2, 0x42]),
                ],
                vec![reply(&[0x11, 0xff, 0x00, 0x0d, 0x04, 0x00, 0x00])],
            ]);
        let mut speakers = Speakers::new(&G560);
        let summary = speakers.probe_with_mark(&mut io, 0x42).unwrap();
        assert_eq!(
            summary,
            "HID++ 4.2; 0x8070 at index 4; lighting uses index 4"
        );
        let writes = io.writes();
        assert_eq!(writes.len(), 2, "two queries, no lighting packet");
        assert_eq!(&writes[1][..6], &[0x11, 0xff, 0x00, 0x0d, 0x80, 0x70]);
        assert_eq!(speakers.firmware().as_deref(), Some("HID++ 4.2"));
    }

    #[test]
    fn probe_rejects_wrong_or_missing_replies() {
        let mut speakers = Speakers::new(&G560);
        // Mark mismatch is somebody else's ping; nothing else arrives.
        let mut io =
            MockIo::new().with_replies([vec![reply(&[0x11, 0xff, 0x00, 0x1d, 4, 2, 0x41])]]);
        assert!(matches!(
            speakers.probe_with_mark(&mut io, 0x42),
            Err(Fault::Rejected(_))
        ));
        // HID++ 1.0 error reply.
        let mut io =
            MockIo::new().with_replies([vec![reply(&[0x10, 0xff, 0x8f, 0x00, 0x1d, 0x01, 0])]]);
        assert!(matches!(
            speakers.probe_with_mark(&mut io, 0x42),
            Err(Fault::Rejected(_))
        ));
        // HID++ 2.0 error reply.
        let mut io =
            MockIo::new().with_replies([vec![reply(&[0x11, 0xff, 0xff, 0x00, 0x1d, 0x05, 0])]]);
        assert!(matches!(
            speakers.probe_with_mark(&mut io, 0x42),
            Err(Fault::Rejected(_))
        ));
        // Protocol 1.x answered through the 2.0 path.
        let mut io =
            MockIo::new().with_replies([vec![reply(&[0x11, 0xff, 0x00, 0x1d, 1, 0, 0x42])]]);
        assert!(matches!(
            speakers.probe_with_mark(&mut io, 0x42),
            Err(Fault::Rejected(_))
        ));
        assert!(io.writes().len() == 1, "no further packets after rejection");
    }

    /// Replies of a wired device with 0x8070 at index 0x0B and three zones: zone 0 has
    /// the fixed colour as its second effect, zone 1 as its first, zone 2 not at all.
    fn color_led_device(mark: u8) -> MockIo {
        let ix = 0x0b;
        MockIo::new()
            .with_reads([reply(&[0x11, 0xff, ix, 0x00, 1, 1, 1])]) // stale, drained
            .with_replies([
                vec![reply(&[0x11, 0xff, 0x00, 0x1d, 4, 2, mark])],
                vec![reply(&[0x11, 0xff, 0x00, 0x0d, ix, 0x00, 0x00])],
                vec![reply(&[0x11, 0xff, ix, 0x0d, 3, 0, 0, 0, 0])],
                // Zone 0: an unrelated notification first, then the zone info.
                vec![
                    reply(&[0x11, 0xff, ix, 0x00, 9, 9, 9]),
                    reply(&[0x11, 0xff, ix, 0x1d, 0, 0x00, 0x01, 3, 1]),
                ],
                vec![reply(&[0x11, 0xff, ix, 0x2d, 0, 0, 0x00, 0x00])],
                vec![reply(&[0x11, 0xff, ix, 0x2d, 0, 1, 0x00, 0x01])],
                vec![reply(&[0x11, 0xff, ix, 0x1d, 1, 0x00, 0x02, 2, 1])],
                vec![reply(&[0x11, 0xff, ix, 0x2d, 1, 0, 0x00, 0x01])],
                vec![reply(&[0x11, 0xff, ix, 0x1d, 2, 0x00, 0x04, 1, 1])],
                vec![reply(&[0x11, 0xff, ix, 0x2d, 2, 0, 0x00, 0x03])],
            ])
    }

    #[test]
    fn color_led_probe_reads_zones_and_fixed_colour_effects() {
        let mut device = ColorLed::new(&LAYOUT_MOUSE);
        let mut io = color_led_device(0x42);
        let summary = device.probe_with_mark(&mut io, 0x42).unwrap();
        assert_eq!(
            summary,
            "HID++ 4.2; 0x8070 at index 11; 3 zone(s), 2 with fixed colour"
        );
        assert_eq!(device.zones, vec![(0, 1), (1, 0)]);
        assert_eq!(device.parts()[0].points.len(), 2);
        let writes = io.writes();
        // Ping, lookup, getInfo, then zone 0 (info, 2 effects), zone 1 (info, 1 effect)
        // and zone 2 (info, 1 effect).
        assert_eq!(writes.len(), 10, "queries only");
        assert_eq!(&writes[2][..4], &[0x11, 0xff, 0x0b, 0x0d]);
        assert_eq!(&writes[3][..5], &[0x11, 0xff, 0x0b, 0x1d, 0]);
        assert_eq!(&writes[5][..6], &[0x11, 0xff, 0x0b, 0x2d, 0, 1]);
        device.write(&mut io, &[[1, 2, 3], [4, 5, 6]]).unwrap();
        let writes = io.writes();
        assert_eq!(writes.len(), 12);
        assert_eq!(
            &writes[10][..10],
            &[0x11, 0xff, 0x0b, 0x3e, 0, 1, 1, 2, 3, 2]
        );
        assert_eq!(
            &writes[11][..10],
            &[0x11, 0xff, 0x0b, 0x3e, 1, 0, 4, 5, 6, 2]
        );
        assert!(writes[10][10..].iter().all(|&b| b == 0), "persistence 0");
    }

    #[test]
    fn color_led_probe_rejects_devices_without_the_feature() {
        for answer in [
            vec![reply(&[0x11, 0xff, 0x00, 0x0d, 0x00, 0x00, 0x00])], // absent
            vec![reply(&[0x11, 0xff, 0xff, 0x00, 0x0d, 0x05])],       // error
            vec![],                                                   // silence
        ] {
            let mut io = MockIo::new()
                .with_replies([vec![reply(&[0x11, 0xff, 0x00, 0x1d, 4, 2, 7])], answer]);
            let mut device = ColorLed::new(&LAYOUT_MOUSE);
            assert!(matches!(
                device.probe_with_mark(&mut io, 7),
                Err(Fault::Rejected(_))
            ));
            assert_eq!(io.writes().len(), 2, "no call after a rejection");
        }
        // Zones without the fixed-colour effect: nothing to drive.
        let ix = 0x07;
        let mut io = MockIo::new().with_replies([
            vec![reply(&[0x11, 0xff, 0x00, 0x1d, 4, 2, 7])],
            vec![reply(&[0x11, 0xff, 0x00, 0x0d, ix, 0x00, 0x00])],
            vec![reply(&[0x11, 0xff, ix, 0x0d, 1])],
            vec![reply(&[0x11, 0xff, ix, 0x1d, 0, 0, 1, 1, 1])],
            vec![reply(&[0x11, 0xff, ix, 0x2d, 0, 0, 0x00, 0x0a])],
        ]);
        let mut device = ColorLed::new(&LAYOUT_MOUSE);
        assert!(matches!(
            device.probe_with_mark(&mut io, 7),
            Err(Fault::Rejected(_))
        ));
        // A dry run formats nothing: the feature index only comes from the device.
        let mut device = ColorLed::new(&LAYOUT_MOUSE);
        device.assume();
        let mut io = MockIo::new();
        device.write(&mut io, &[[1, 1, 1]]).unwrap();
        assert!(io.sent.is_empty());
    }

    static LAYOUT_MOUSE: ColorLedLayout = ColorLedLayout { part: ZONES_MOUSE };

    #[test]
    fn logitech_experimental_rows_are_volatile() {
        use crate::devices::{Family, experimental};
        let rows = experimental::rows_of(|f| matches!(f, Family::LogitechColorLed(_)));
        assert_eq!(rows.len(), 6);
        for row in rows {
            let Family::LogitechColorLed(layout) = row.family else {
                unreachable!()
            };
            let mut device = ColorLed::new(layout);
            let mut io = color_led_device(0x5a);
            device.probe_with_mark(&mut io, 0x5a).unwrap();
            device.init(&mut io).unwrap();
            for n in 0..12u8 {
                device.write(&mut io, &[[n, 0, 0], [0, n, 0]]).unwrap();
            }
            device.release(&mut io);
            assert!(io.feature_reports().is_empty());
            let writes = io.writes();
            assert_eq!(writes.len(), 10 + 12 * 2, "{}", row.model);
            for report in &writes {
                assert_eq!(
                    forbidden(report, &[(0x0b, COLOR_LED_EFFECTS)]),
                    None,
                    "{}: {}",
                    row.model,
                    crate::devices::io::hex(report)
                );
            }
            assert!(
                writes[10..]
                    .iter()
                    .all(|w| w[3] >> 4 == 3 && w[PERSISTENCE] == 0)
            );
        }
        // The deny-list refuses stored effects and every other feature or function.
        let features = [(0x0b, COLOR_LED_EFFECTS), (0x0c, 0x8071), (0x0d, 0x8100)];
        let mut stored = effect_packet(0x0b, 0x3e, 0, 1, [1, 2, 3]);
        assert_eq!(forbidden(&stored, &features), None);
        for persistence in [1, 2] {
            stored[PERSISTENCE] = persistence;
            assert!(forbidden(&stored, &features).is_some());
        }
        for function in [5u8, 10, 11, 13, 15] {
            let mut call = [0; LONG_LEN];
            call[..4].copy_from_slice(&[LONG, DEVICE, 0x0b, function << 4 | 0x0e]);
            assert!(forbidden(&call, &features).is_some(), "0x8070 fn{function}");
        }
        let mut call = [0; LONG_LEN];
        call[..4].copy_from_slice(&[LONG, DEVICE, 0x0c, 0x1e]);
        call[16] = 0x01;
        assert!(forbidden(&call, &features).is_some(), "0x8071 is not used");
        call[2] = 0x0d;
        assert!(forbidden(&call, &features).is_some(), "onboard profiles");
        call[2] = 0x22;
        assert!(forbidden(&call, &features).is_some(), "unknown index");
        let register = [0x10, 0xff, 0x80, 0x00, 0, 0, 0];
        assert!(
            forbidden(&register, &features).is_some(),
            "HID++ 1.0 register"
        );
    }

    #[test]
    fn missing_feature_lookup_is_informational() {
        let mut io = MockIo::new().with_replies([vec![reply(&[0x11, 0xff, 0x00, 0x1d, 4, 2, 7])]]);
        let summary = Speakers::new(&G560).probe_with_mark(&mut io, 7).unwrap();
        assert!(summary.contains("unanswered"));
    }

    #[test]
    fn lighting_feature_elsewhere_or_absent_is_rejected() {
        for index in [0u8, 5] {
            let mut io = MockIo::new().with_replies([
                vec![reply(&[0x11, 0xff, 0x00, 0x1d, 4, 2, 9])],
                vec![reply(&[0x11, 0xff, 0x00, 0x0d, index, 0x00, 0x00])],
            ]);
            let result = Speakers::new(&G560).probe_with_mark(&mut io, 9);
            assert!(matches!(result, Err(Fault::Rejected(_))), "index {index}");
            assert_eq!(io.writes().len(), 2, "no lighting packet after a rejection");
        }
    }
}
