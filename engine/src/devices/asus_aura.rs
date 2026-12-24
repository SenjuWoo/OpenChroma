//! ASUS Aura USB mainboard LED controllers (0B05:19AF on the ROG STRIX B850-F).
//! Notes: docs/protocols/asus-aura.md.

use super::io::{Blocks, Io, await_reply, drain, hex};
use super::{Fault, PartSpec, Protocol, home, vertical_points};

/// Default (centre, extent) for ARGB header parts 1..3 on the desk canvas.
const ARGB_SLOTS: [([f32; 2], [f32; 2]); 3] = [
    ([0.455, 0.1], [0.56, 0.026]),
    ([0.455, 0.585], [0.34, 0.026]),
    ([0.91, 0.87], [0.11, 0.024]),
];

fn horizontal_points(count: usize) -> Vec<[f32; 2]> {
    (0..count)
        .map(|i| [(i as f32 + 0.5) / count as f32, 0.5])
        .collect()
}
use chroma_core::{DeviceSettings, Kind, PartInfo, Rgb};
use std::time::{Duration, Instant};

pub const REPORT_LEN: usize = 65;
/// Every report starts with report id 0xEC.
const ID: u8 = 0xec;
const FIRMWARE_QUERY: u8 = 0x82;
const FIRMWARE_REPLY: u8 = 0x02;
const CONFIG_QUERY: u8 = 0xb0;
const CONFIG_REPLY: u8 = 0x30;
const SET_EFFECT: u8 = 0x35;
const DIRECT: u8 = 0x40;
const EFFECT_DIRECT: u8 = 0xff;
const APPLY: u8 = 0x80;
/// Direct channel that addresses the fixed mainboard LEDs (onboard + 12 V headers).
const MAINBOARD_DIRECT: u8 = 0x04;
pub const LEDS_PER_PACKET: usize = 20;
pub const MAX_STRIP: u16 = 120;
/// LEDs driven on a header the user never set up: enough for a typical chain of
/// fans, so they light at once. Colours sent past the last real LED do nothing.
pub const DEFAULT_STRIP: u16 = 60;
/// Sanity bound for the ARGB channel count read from the config table.
const MAX_ARGB_CHANNELS: u8 = 8;
/// Offsets into the config reply (report id at 0, table from 4).
const CFG_ARGB_CHANNELS: usize = 6;
const CFG_MAINBOARD_LEDS: usize = 31;
const CFG_RGB_HEADERS: usize = 33;
const REPLY_TIMEOUT: Duration = Duration::from_millis(300);
/// Init command both reference implementations send before direct mode; meaning not
/// established (OpenRGB calls it "Gen1"). Off unless the descriptor enables it.
const GEN1_INIT: [u8; 5] = [ID, 0x52, 0x53, 0x00, 0x01];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Topology {
    /// LEDs on the board itself.
    pub onboard: u8,
    /// Non-addressable 12 V RGB headers, one LED each, after the onboard LEDs.
    pub rgb_headers: u8,
    /// Addressable 5 V headers, each its own direct channel.
    pub argb_channels: u8,
}

impl Topology {
    fn mainboard_leds(&self) -> usize {
        usize::from(self.onboard) + usize::from(self.rgb_headers)
    }
}

/// Per-board correction applied when the firmware string starts with `firmware`.
pub struct AuraOverride {
    pub firmware: &'static str,
    pub topology: Topology,
}

/// How effect-mode channels are numbered (direct channels never change: mainboard 4,
/// ARGB header i is i).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Numbering {
    /// From the firmware string: "AULA3-AR32" numbers ARGB headers 0..n and the
    /// mainboard n (OpenRGB); everything else puts the mainboard at 0 and ARGB
    /// headers at 1..=n.
    Auto,
    // Selectable per board in the descriptor once bring-up pins the numbering.
    #[allow(dead_code)]
    MainboardFirst,
    #[allow(dead_code)]
    ArgbFirst,
}

pub struct AuraLayout {
    /// The board part (onboard LEDs); its points are generated from the topology.
    pub board: PartSpec,
    /// Topology assumed in dry runs (what the probe reads on the reference board).
    pub fallback: Topology,
    /// Per-board override hook, consulted before the config table.
    pub overrides: &'static [AuraOverride],
    /// Effect channel numbering; `Auto` unless bring-up shows otherwise.
    pub numbering: Numbering,
    /// Send `EC 52 53 00 01` at init.
    pub gen1_init: bool,
}

pub static STRIX_B850_F: AuraLayout = AuraLayout {
    board: PartSpec {
        key: "onboard",
        name: "Onboard LEDs",
        kind: Kind::Motherboard,
        home: [0.91, 0.42],
        extent: [0.12, 0.45],
        spread: [0.041, 0.07],
        points: &[],
    },
    // Read from this board's config table (firmware AULA3-AR32-0309): two mainboard
    // LEDs, a 12 V header count (4) larger than the LED total, so no 12 V headers, and
    // three ARGB channels. Used only when the firmware string does not match the
    // override below (which adds the two 12 V header LEDs).
    fallback: Topology {
        onboard: 2,
        rgb_headers: 0,
        argb_channels: 3,
    },
    // The SignalRGB reference plugin's board table drives this board as 2 onboard LEDs
    // plus 2 12 V RGB header LEDs on the mainboard channel. Applied since 0.3.1 while
    // the maintainer's fans stayed dark. Not confirmed on hardware: if the board has no
    // 12 V header, the controller receives 2 colours it does not show.
    overrides: &[AuraOverride {
        firmware: "AULA3-AR32-03",
        topology: Topology {
            onboard: 2,
            rgb_headers: 2,
            argb_channels: 3,
        },
    }],
    numbering: Numbering::Auto,
    // Its three ARGB headers are Gen 2: without this mode packet (sent by OpenRGB and
    // SignalRGB before direct mode) connected fans stayed dark. Volatile; no commit.
    gen1_init: true,
};

/// Experimental mainboard-class controllers (ADR-024; 18F3, 1939, 1AA6, 1BED in
/// docs/protocols/experimental-candidates.md section 2). Same packets as the verified
/// 19AF; the topology always comes from the device's config table. The fallback is only
/// what a dry run shows. `EC 52 53 00 01` is on the family's never-send list, so
/// `gen1_init` stays off.
pub static MAINBOARD: AuraLayout = AuraLayout {
    board: PartSpec {
        key: "onboard",
        name: "Onboard LEDs",
        kind: Kind::Motherboard,
        home: [0.91, 0.42],
        extent: [0.12, 0.45],
        spread: [0.041, 0.07],
        points: &[],
    },
    fallback: Topology {
        onboard: 1,
        rgb_headers: 0,
        argb_channels: 1,
    },
    overrides: &[],
    numbering: Numbering::Auto,
    gen1_init: false,
};

pub struct Aura {
    layout: &'static AuraLayout,
    topology: Topology,
    firmware: Option<String>,
    /// LED count per ARGB channel (0..=120).
    lengths: Vec<u16>,
    /// Fans and strips the user added per ARGB channel (shape on the canvas).
    chains: Vec<Vec<chroma_core::components::Component>>,
    /// Whether each ARGB channel has been switched to direct mode on this handle.
    direct: Vec<bool>,
    /// What every channel shows: the mainboard channel first, then the ARGB channels.
    shown: Blocks,
}

impl Aura {
    pub fn new(layout: &'static AuraLayout) -> Self {
        let mut aura = Self {
            layout,
            topology: Topology {
                onboard: 0,
                rgb_headers: 0,
                argb_channels: 0,
            },
            firmware: None,
            lengths: Vec::new(),
            chains: Vec::new(),
            direct: Vec::new(),
            shown: Blocks::default(),
        };
        aura.adopt(layout.fallback);
        aura
    }

    /// Sends `colors` to a channel unless it already shows them.
    fn show(
        &mut self,
        io: &mut dyn Io,
        block: usize,
        channel: u8,
        colors: &[Rgb],
    ) -> Result<(), Fault> {
        let now = Instant::now();
        if self.shown.due(block, colors, now) {
            send_channel(io, channel, colors)?;
            self.shown.sent(block, colors, now);
        }
        Ok(())
    }

    fn adopt(&mut self, topology: Topology) {
        self.topology = topology;
        let channels = usize::from(topology.argb_channels);
        self.lengths.resize(channels, DEFAULT_STRIP);
        self.chains.resize(channels, Vec::new());
        self.direct = vec![false; channels];
    }

    /// Effect-mode channel numbers (mainboard, ARGB channels), see [`Numbering`].
    fn effect_channels(&self) -> (u8, Vec<u8>) {
        let n = self.topology.argb_channels;
        let argb_first = match self.layout.numbering {
            Numbering::Auto => self
                .firmware
                .as_deref()
                .is_some_and(|f| f.starts_with("AULA3-AR32")),
            Numbering::MainboardFirst => false,
            Numbering::ArgbFirst => true,
        };
        if argb_first || self.topology.mainboard_leds() == 0 {
            (n, (0..n).collect())
        } else {
            (0, (1..=n).collect())
        }
    }
}

impl Protocol for Aura {
    fn probe(&mut self, io: &mut dyn Io) -> Result<String, Fault> {
        let mut buf = [0u8; REPORT_LEN];
        drain(io, &mut buf)?;
        io.write(&query(FIRMWARE_QUERY))?;
        let firmware = await_reply(io, REPLY_TIMEOUT, parse_firmware)?;
        drain(io, &mut buf)?;
        io.write(&query(CONFIG_QUERY))?;
        let reply = await_reply(io, REPLY_TIMEOUT, |r| {
            (r.len() >= 34 && r[0] == ID && r[1] == CONFIG_REPLY).then(|| r.to_vec())
        })?
        .ok_or_else(|| Fault::Rejected("no Aura configuration reply".into()))?;
        let table = parse_topology(&reply)?;
        let override_hit = firmware.as_deref().and_then(|f| {
            self.layout
                .overrides
                .iter()
                .find(|o| f.starts_with(o.firmware))
        });
        let topology = override_hit.map_or(table, |o| o.topology);
        self.firmware = firmware;
        self.adopt(topology);
        let end = reply.len().min(REPORT_LEN);
        Ok(format!(
            "firmware {}; config {}; onboard {}, 12V {}, ARGB {}{}",
            self.firmware.as_deref().unwrap_or("unknown"),
            hex(&reply[4..end]),
            topology.onboard,
            topology.rgb_headers,
            topology.argb_channels,
            if override_hit.is_some() {
                " (board override)"
            } else {
                ""
            }
        ))
    }

    fn assume(&mut self) -> String {
        self.adopt(self.layout.fallback);
        "dry run: probe skipped, reference topology assumed".into()
    }

    fn parts(&self) -> Vec<PartInfo> {
        let board = &self.layout.board;
        let mut parts = Vec::new();
        if self.topology.onboard > 0 {
            parts.push(PartInfo {
                points: vertical_points(usize::from(self.topology.onboard)),
                ..board.info()
            });
        }
        for k in 0..self.topology.rgb_headers {
            parts.push(PartInfo {
                key: format!("rgb{}", k + 1),
                name: format!("12V RGB header {}", k + 1),
                kind: Kind::Strip,
                extent: [0.04, 0.05],
                home: home([(0.87 + 0.05 * f32::from(k)).min(0.98), 0.72]),
                spread: [0.041, 0.07],
                points: vec![[0.5, 0.5]],
                adjustable: false,
            });
        }
        for (c, &length) in self.lengths.iter().enumerate() {
            let slot = ARGB_SLOTS[c.min(ARGB_SLOTS.len() - 1)];
            // Fans show as rings when the user said what is plugged in.
            let (extent, points) = chroma_core::components::chain_layout(&self.chains[c], length)
                .unwrap_or_else(|| (slot.1, horizontal_points(usize::from(length))));
            parts.push(PartInfo {
                key: format!("argb{}", c + 1),
                name: format!("ARGB header {}", c + 1),
                kind: Kind::Strip,
                // Default spots for typical case strips: a long top strip, a shorter
                // mid strip and a short one near the board; users drag them anywhere.
                extent,
                home: home(slot.0),
                spread: [0.03, 0.05],
                points,
                adjustable: true,
            });
        }
        parts
    }

    fn configure(&mut self, settings: &DeviceSettings) {
        for (c, length) in self.lengths.iter_mut().enumerate() {
            let key = format!("argb{}", c + 1);
            *length = settings
                .strip_length(&key)
                .unwrap_or(DEFAULT_STRIP)
                .min(MAX_STRIP);
            self.chains[c] = settings.components.get(&key).cloned().unwrap_or_default();
        }
    }

    fn init(&mut self, io: &mut dyn Io) -> Result<(), Fault> {
        self.shown.forget();
        if self.layout.gen1_init {
            io.write(&padded(&GEN1_INIT))?;
        }
        let (mainboard, argb) = self.effect_channels();
        if self.topology.mainboard_leds() > 0 {
            io.write(&effect_direct(mainboard))?;
        }
        for (c, &length) in self.lengths.iter().enumerate() {
            // Unused headers keep their firmware effect until a length is set.
            self.direct[c] = length > 0;
            if length > 0 {
                io.write(&effect_direct(argb[c]))?;
            }
        }
        Ok(())
    }

    fn write(&mut self, io: &mut dyn Io, frame: &[Rgb]) -> Result<(), Fault> {
        // Inventory order: onboard, 12 V headers (both on the mainboard channel, in
        // that wire order), then each ARGB channel.
        let fixed = self.topology.mainboard_leds().min(frame.len());
        self.show(io, 0, MAINBOARD_DIRECT, &frame[..fixed])?;
        let (_, argb) = self.effect_channels();
        let mut offset = fixed;
        for c in 0..self.lengths.len() {
            let length = usize::from(self.lengths[c]);
            if length == 0 {
                // Switched off while driven: blank it once instead of freezing on the
                // last frame. After a restart it shows its own firmware effect again.
                if self.direct[c] {
                    self.show(io, c + 1, c as u8, &[[0, 0, 0]; MAX_STRIP as usize])?;
                    self.direct[c] = false;
                }
                continue;
            }
            if !self.direct[c] {
                io.write(&effect_direct(argb[c]))?;
                self.direct[c] = true;
                self.shown.forget_block(c + 1);
            }
            let end = (offset + length).min(frame.len());
            self.show(io, c + 1, c as u8, &frame[offset..end])?;
            offset = end;
        }
        Ok(())
    }

    fn min_interval(&self) -> Duration {
        Duration::from_millis(16)
    }

    fn firmware(&self) -> Option<String> {
        self.firmware.clone()
    }
}

fn padded(bytes: &[u8]) -> [u8; REPORT_LEN] {
    let mut report = [0; REPORT_LEN];
    report[..bytes.len()].copy_from_slice(bytes);
    report
}

fn query(command: u8) -> [u8; REPORT_LEN] {
    padded(&[ID, command])
}

/// `EC 35 <effect channel> 00 00 FF`: volatile direct mode (no commit is ever sent).
pub fn effect_direct(channel: u8) -> [u8; REPORT_LEN] {
    padded(&[ID, SET_EFFECT, channel, 0x00, 0x00, EFFECT_DIRECT])
}

/// `EC 40 <channel | 0x80 on the last packet> <start> <count>` + RGB triplets.
pub fn direct_packet(channel: u8, start: usize, colors: &[Rgb], apply: bool) -> [u8; REPORT_LEN] {
    let mut report = [0; REPORT_LEN];
    let flags = channel | if apply { APPLY } else { 0 };
    report[..5].copy_from_slice(&[ID, DIRECT, flags, start as u8, colors.len() as u8]);
    let (slots, _) = report[5..].as_chunks_mut::<3>();
    for (slot, color) in slots.iter_mut().zip(colors) {
        *slot = *color;
    }
    report
}

fn send_channel(io: &mut dyn Io, channel: u8, colors: &[Rgb]) -> Result<(), Fault> {
    let packets = colors.len().div_ceil(LEDS_PER_PACKET);
    for (index, batch) in colors.chunks(LEDS_PER_PACKET).enumerate() {
        let start = index * LEDS_PER_PACKET;
        io.write(&direct_packet(channel, start, batch, index + 1 == packets))?;
    }
    Ok(())
}

/// `EC 02` + up to 16 ASCII bytes.
pub fn parse_firmware(reply: &[u8]) -> Option<String> {
    if reply.len() < 18 || reply[0] != ID || reply[1] != FIRMWARE_REPLY {
        return None;
    }
    let text: String = reply[2..18]
        .iter()
        .take_while(|&&b| b != 0)
        .map(|&b| if b.is_ascii_graphic() { b as char } else { ' ' })
        .collect();
    Some(text.trim().to_owned())
}

/// Topology from the config reply: ARGB channel count, total mainboard LEDs (onboard
/// plus 12 V headers) and the 12 V header count.
pub fn parse_topology(reply: &[u8]) -> Result<Topology, Fault> {
    if reply.len() < 34 || reply[0] != ID || reply[1] != CONFIG_REPLY {
        return Err(Fault::Rejected("malformed Aura configuration reply".into()));
    }
    let argb_channels = reply[CFG_ARGB_CHANNELS];
    let total = reply[CFG_MAINBOARD_LEDS];
    let mut rgb_headers = reply[CFG_RGB_HEADERS];
    if argb_channels > MAX_ARGB_CHANNELS {
        return Err(Fault::Rejected(format!(
            "implausible Aura topology ({argb_channels} ARGB channels)"
        )));
    }
    if total < rgb_headers {
        rgb_headers = 0;
    }
    Ok(Topology {
        onboard: total - rgb_headers,
        rgb_headers,
        argb_channels,
    })
}

/// Why an output report may not be sent, or `None` when it is on the allow-list of
/// docs/protocols/experimental-candidates.md 2.1: the `EC 82` and `EC B0` queries,
/// `EC 35 <ch> 00 00 <mode>` and `EC 40` direct frames. Never: `EC 3F 55` (commit),
/// `EC 35`/`EC 36` with the shutdown flag, `EC 36` effect colours, `EC 3B`,
/// `EC 52 53 00 01`, or anything else.
#[cfg(test)]
pub(crate) fn forbidden(report: &[u8]) -> Option<String> {
    if report.len() != REPORT_LEN || report[0] != ID {
        return Some(format!("not a 65-byte EC report ({} bytes)", report.len()));
    }
    match report[1] {
        FIRMWARE_QUERY | CONFIG_QUERY if report[2..].iter().all(|&b| b == 0) => None,
        FIRMWARE_QUERY | CONFIG_QUERY => Some("query with arguments".into()),
        SET_EFFECT if report[3] == 0 && report[4] == 0 => None,
        SET_EFFECT => Some(format!(
            "EC 35 with flags {:02x} {:02x} (shutdown or stored effect)",
            report[3], report[4]
        )),
        DIRECT => None,
        0x3f if report[2] == 0x55 => Some("EC 3F 55 (commit)".into()),
        0x3f if report[2] == 0xaa => Some("EC 3F AA (transaction)".into()),
        0x3b => Some("EC 3B (addressable config)".into()),
        other => Some(format!("opcode EC {other:02x} is not allowed")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::io::MockIo;

    #[test]
    fn asus_experimental_rows_never_commit() {
        use crate::devices::{Family, experimental};
        let rows = experimental::rows_of(|f| matches!(f, Family::AsusAura(_)));
        assert_eq!(rows.len(), 4);
        for row in rows {
            for firmware in ["AULA3-AR32-0101", "AULA2-AR42-0207", ""] {
                let mut protocol = row.family.build();
                let mut io = MockIo::new().with_replies([
                    if firmware.is_empty() {
                        vec![]
                    } else {
                        vec![firmware_reply(firmware)]
                    },
                    // 3 mainboard LEDs of which 1 is a 12 V header, 2 ARGB channels.
                    vec![config_reply(2, 3, 1)],
                ]);
                protocol.probe(&mut io).unwrap();
                assert_eq!(
                    io.writes().len(),
                    2,
                    "{}: probe sends queries only",
                    row.model
                );
                let mut settings = DeviceSettings::default();
                settings.strip_lengths.insert("argb1".into(), 30);
                protocol.configure(&settings);
                protocol.init(&mut io).unwrap();
                for n in 0..60u8 {
                    if n == 20 {
                        // A strip turned on later switches that channel then.
                        settings.strip_lengths.insert("argb2".into(), 120);
                        protocol.configure(&settings);
                    }
                    if n == 40 {
                        settings.strip_lengths.insert("argb1".into(), 0);
                        protocol.configure(&settings);
                    }
                    let leds: usize = protocol.parts().iter().map(|p| p.points.len()).sum();
                    let frame: Vec<Rgb> = (0..leds).map(|i| [n, i as u8, 0x55]).collect();
                    protocol.write(&mut io, &frame).unwrap();
                }
                protocol.release(&mut io);
                assert!(io.feature_reports().is_empty(), "no feature reports");
                let writes = io.writes();
                assert!(writes.len() > 60 * 3, "{}: frames were sent", row.model);
                for report in &writes {
                    assert_eq!(forbidden(report), None, "{}: {}", row.model, hex(report));
                    assert!(!report.starts_with(&[ID, 0x3f, 0x55]));
                    assert!(!report.starts_with(&GEN1_INIT));
                }
            }
        }
        // The deny-list itself refuses the known save, commit and unverified opcodes.
        assert!(forbidden(&padded(&[ID, 0x3f, 0x55])).is_some());
        assert!(forbidden(&padded(&[ID, 0x3f, 0xaa])).is_some());
        assert!(forbidden(&padded(&[ID, 0x3b, 0x00])).is_some());
        assert!(forbidden(&padded(&[ID, 0x35, 0, 0x01, 0, 0xff])).is_some());
        assert!(forbidden(&padded(&[ID, 0x36, 0, 0, 0, 1, 2, 3])).is_some());
        assert!(forbidden(&padded(&[ID, 0x3b, 0, 0, 0xff])).is_some());
        assert!(forbidden(&padded(&GEN1_INIT)).is_some());
        assert!(forbidden(&effect_direct(2)).is_none());
        assert!(forbidden(&direct_packet(4, 0, &[[1, 2, 3]], true)).is_none());
    }

    #[test]
    fn experimental_mainboards_reject_a_device_without_config_reply() {
        let mut aura = Aura::new(&MAINBOARD);
        let mut io = MockIo::new().with_replies([vec![firmware_reply("AULA3-AR32-0101")]]);
        assert!(matches!(aura.probe(&mut io), Err(Fault::Rejected(_))));
        assert_eq!(io.writes().len(), 2, "two queries, nothing else");
        assert!(io.writes().iter().all(|w| forbidden(w).is_none()));
    }

    fn config_reply(argb: u8, total: u8, headers: u8) -> Vec<u8> {
        let mut reply = vec![0u8; REPORT_LEN];
        reply[0] = ID;
        reply[1] = CONFIG_REPLY;
        reply[CFG_ARGB_CHANNELS] = argb;
        reply[CFG_MAINBOARD_LEDS] = total;
        reply[CFG_RGB_HEADERS] = headers;
        reply
    }

    fn firmware_reply(text: &str) -> Vec<u8> {
        let mut reply = vec![0u8; REPORT_LEN];
        reply[0] = ID;
        reply[1] = FIRMWARE_REPLY;
        reply[2..2 + text.len()].copy_from_slice(text.as_bytes());
        reply
    }

    /// A board with 2 onboard LEDs, two 12 V headers and three ARGB channels.
    fn two_plus_two() -> Aura {
        let mut aura = Aura::new(&STRIX_B850_F);
        aura.adopt(Topology {
            onboard: 2,
            rgb_headers: 2,
            argb_channels: 3,
        });
        aura
    }

    fn with_lengths(aura: &mut Aura, lengths: &[u16]) {
        let mut settings = DeviceSettings::default();
        for (c, &n) in lengths.iter().enumerate() {
            settings.strip_lengths.insert(format!("argb{}", c + 1), n);
        }
        aura.configure(&settings);
    }

    #[test]
    fn packets_match_reference_bytes() {
        let packet = direct_packet(2, 20, &[[1, 2, 3]], true);
        assert_eq!(&packet[..8], &[0xec, 0x40, 0x82, 20, 1, 1, 2, 3]);
        assert_eq!(packet.len(), 65);
        assert_eq!(&effect_direct(0)[..6], &[0xec, 0x35, 0, 0, 0, 0xff]);
        assert!(effect_direct(3)[6..].iter().all(|&b| b == 0));
    }

    #[test]
    fn topology_parses_config_table() {
        let t = parse_topology(&config_reply(3, 4, 2)).unwrap();
        assert_eq!(
            t,
            Topology {
                onboard: 2,
                rgb_headers: 2,
                argb_channels: 3
            }
        );
        // More headers than LEDs: headers are ignored (as in OpenRGB).
        let t = parse_topology(&config_reply(2, 1, 3)).unwrap();
        assert_eq!((t.onboard, t.rgb_headers, t.argb_channels), (1, 0, 2));
        assert!(parse_topology(&config_reply(40, 4, 2)).is_err());
        assert!(parse_topology(&config_reply(3, 4, 2)[..20]).is_err());
        assert!(parse_topology(&firmware_reply("AULA3")).is_err());
    }

    #[test]
    fn probe_reads_firmware_and_topology() {
        let mut io = MockIo::new()
            .with_reads([config_reply(9, 9, 9)]) // stale, must be drained
            .with_replies([
                vec![firmware_reply("AULA3-AR42-0207")],
                vec![vec![0xec, 0x02, b'X'], config_reply(3, 5, 1)],
            ]);
        let mut aura = Aura::new(&STRIX_B850_F);
        let summary = aura.probe(&mut io).unwrap();
        assert!(summary.starts_with("firmware AULA3-AR42-0207; config "));
        assert!(summary.ends_with("onboard 4, 12V 1, ARGB 3"), "{summary}");
        let writes = io.writes();
        assert_eq!(writes.len(), 2, "two queries only");
        assert_eq!(&writes[0][..2], &[0xec, 0x82]);
        assert_eq!(&writes[1][..2], &[0xec, 0xb0]);
        assert!(
            writes
                .iter()
                .all(|w| w.len() == 65 && w[2..].iter().all(|&b| b == 0))
        );
        assert_eq!(aura.firmware().as_deref(), Some("AULA3-AR42-0207"));
        let keys: Vec<String> = aura.parts().into_iter().map(|p| p.key).collect();
        assert_eq!(keys, ["onboard", "rgb1", "argb1", "argb2", "argb3"]);
    }

    #[test]
    fn probe_rejects_missing_or_wrong_config_reply() {
        let mut io = MockIo::new().with_replies([vec![], vec![firmware_reply("AULA3-AR32-0207")]]);
        let mut aura = Aura::new(&STRIX_B850_F);
        assert!(matches!(aura.probe(&mut io), Err(Fault::Rejected(_))));
        assert_eq!(io.writes().len(), 2);
    }

    #[test]
    fn board_override_wins_over_config_table() {
        static OVERRIDDEN: AuraLayout = AuraLayout {
            overrides: &[AuraOverride {
                firmware: "AULA3-TEST",
                topology: Topology {
                    onboard: 2,
                    rgb_headers: 2,
                    argb_channels: 3,
                },
            }],
            ..STRIX_B850_F
        };
        let mut io = MockIo::new().with_replies([
            vec![firmware_reply("AULA3-TEST-0001")],
            vec![config_reply(1, 7, 0)],
        ]);
        let mut aura = Aura::new(&OVERRIDDEN);
        let summary = aura.probe(&mut io).unwrap();
        assert!(summary.ends_with("onboard 2, 12V 2, ARGB 3 (board override)"));
    }

    #[test]
    fn header_switched_off_while_driven_is_blanked_once() {
        let mut aura = Aura::new(&STRIX_B850_F);
        with_lengths(&mut aura, &[10, 0, 0]);
        let fixed = aura.topology.mainboard_leds();
        let mut io = MockIo::new();
        aura.init(&mut io).unwrap();
        aura.write(&mut io, &vec![[9, 9, 9]; fixed + 10]).unwrap();
        with_lengths(&mut aura, &[0, 0, 0]);
        let header0 = |io: &MockIo| -> Vec<Vec<u8>> {
            io.writes()
                .iter()
                .filter(|w| w[1] == DIRECT && w[2] & 0x7f == 0)
                .map(|w| w.to_vec())
                .collect()
        };
        let mut io = MockIo::new();
        aura.write(&mut io, &vec![[9, 9, 9]; fixed]).unwrap();
        let blank = header0(&io);
        assert_eq!(
            blank.len(),
            usize::from(MAX_STRIP).div_ceil(LEDS_PER_PACKET)
        );
        assert!(
            blank.iter().all(|w| w[5..].iter().all(|&b| b == 0)),
            "black"
        );
        let mut io = MockIo::new();
        aura.write(&mut io, &vec![[9, 9, 9]; fixed]).unwrap();
        assert!(header0(&io).is_empty(), "only once");
        assert!(io.writes().iter().all(|w| w[1] != 0x35), "no effect change");
    }

    #[test]
    fn init_switches_mainboard_and_used_channels_to_direct() {
        // Channel numbering only; the Gen 1 packet is covered by its own test.
        static PLAIN: AuraLayout = AuraLayout {
            gen1_init: false,
            ..STRIX_B850_F
        };
        let mut aura = Aura::new(&PLAIN);
        with_lengths(&mut aura, &[10, 0, 1]);
        let mut io = MockIo::new();
        aura.init(&mut io).unwrap();
        let channels: Vec<u8> = io.writes().iter().map(|w| w[2]).collect();
        // Mainboard effect channel 0, ARGB 1 and 3 are effect channels 1 and 3.
        assert_eq!(channels, vec![0, 1, 3]);
        assert!(io.writes().iter().all(|w| w[1] == 0x35 && w[5] == 0xff));

        // "AULA3-AR32" firmware numbers ARGB channels from 0, mainboard last.
        aura.firmware = Some("AULA3-AR32-0207".into());
        let mut io = MockIo::new();
        aura.init(&mut io).unwrap();
        let channels: Vec<u8> = io.writes().iter().map(|w| w[2]).collect();
        assert_eq!(channels, vec![3, 0, 2]);

        // The descriptor can pin the numbering regardless of firmware.
        static PINNED: AuraLayout = AuraLayout {
            numbering: Numbering::MainboardFirst,
            ..PLAIN
        };
        let mut pinned = Aura::new(&PINNED);
        pinned.firmware = Some("AULA3-AR32-0309".into());
        with_lengths(&mut pinned, &[1, 1, 1]);
        let mut io = MockIo::new();
        pinned.init(&mut io).unwrap();
        let channels: Vec<u8> = io.writes().iter().map(|w| w[2]).collect();
        assert_eq!(channels, vec![0, 1, 2, 3]);
    }

    #[test]
    fn live_config_table_of_the_reference_board_parses() {
        // Config reply captured by live_probe on the ROG STRIX B850-F (bytes 4..).
        let table = "1e9f03010000783c00010000783c00010000783c00000000000000020504";
        let mut reply = vec![0xec, 0x30, 0x00, 0x00];
        reply.extend(
            (0..table.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&table[i..i + 2], 16).unwrap()),
        );
        reply.resize(REPORT_LEN, 0);
        assert_eq!(parse_topology(&reply).unwrap(), STRIX_B850_F.fallback);
    }

    #[test]
    fn gen1_init_is_behind_the_descriptor_flag() {
        static WITH_GEN1: AuraLayout = AuraLayout {
            gen1_init: true,
            ..STRIX_B850_F
        };
        let mut io = MockIo::new();
        Aura::new(&WITH_GEN1).init(&mut io).unwrap();
        assert_eq!(&io.writes()[0][..5], &[0xec, 0x52, 0x53, 0x00, 0x01]);
        let mut io = MockIo::new();
        Aura::new(&STRIX_B850_F).init(&mut io).unwrap();
        assert_eq!(
            &io.writes()[0][..5],
            &GEN1_INIT,
            "the verified board sends it first"
        );
        assert!(
            io.writes().iter().all(|w| w[1] != 0x3f && w[1] != 0x3b),
            "never a commit or save"
        );
        let mut io = MockIo::new();
        Aura::new(&MAINBOARD).init(&mut io).unwrap();
        assert!(
            io.writes().iter().all(|w| w[1] != 0x52),
            "experimental boards never"
        );
    }

    #[test]
    fn frame_maps_to_mainboard_then_argb_channels() {
        let mut aura = two_plus_two();
        with_lengths(&mut aura, &[0, 45, 0]);
        let led_count: usize = aura.parts().iter().map(|p| p.points.len()).sum();
        assert_eq!(led_count, 4 + 45);
        let frame: Vec<Rgb> = (0..led_count).map(|i| [i as u8, 0, 0]).collect();
        let mut io = MockIo::new();
        aura.write(&mut io, &frame).unwrap();
        let writes = io.writes();
        // Mainboard (4 LEDs, one packet with apply), then ARGB 2: mode switch to
        // effect channel 2, then 20 + 20 + 5 LEDs on direct channel 1.
        assert_eq!(&writes[0][..9], &[0xec, 0x40, 0x84, 0, 4, 0, 0, 0, 1]);
        assert_eq!(&writes[1][..6], &[0xec, 0x35, 2, 0, 0, 0xff]);
        assert_eq!(&writes[2][..6], &[0xec, 0x40, 0x01, 0, 20, 4]);
        assert_eq!(&writes[3][..6], &[0xec, 0x40, 0x01, 20, 20, 24]);
        assert_eq!(&writes[4][..6], &[0xec, 0x40, 0x81, 40, 5, 44]);
        assert_eq!(writes.len(), 5);
        // The next frame does not repeat the mode switch, and a channel that already
        // shows its colours is left alone.
        let mut io = MockIo::new();
        let mut frame = frame;
        frame[4 + 44] = [0, 0, 1];
        aura.write(&mut io, &frame).unwrap();
        assert!(io.writes().iter().all(|w| w[1] == 0x40 && w[2] & 0x7f == 1));
        assert_eq!(io.writes().len(), 3);
        io.clear();
        aura.write(&mut io, &frame).unwrap();
        assert!(io.writes().is_empty());
        // After a resume every channel is sent again.
        aura.init(&mut io).unwrap();
        io.clear();
        aura.write(&mut io, &frame).unwrap();
        assert_eq!(io.writes().len(), 4);
    }

    #[test]
    fn strip_lengths_clamp_and_zero_length_parts_stay_present() {
        let mut aura = two_plus_two();
        with_lengths(&mut aura, &[0, 1, 300]);
        let parts = aura.parts();
        let argb: Vec<usize> = parts
            .iter()
            .filter(|p| p.adjustable)
            .map(|p| p.points.len())
            .collect();
        assert_eq!(argb, vec![0, 1, 120]);
        let frame = vec![[7, 7, 7]; 4 + 121];
        let mut io = MockIo::new();
        aura.write(&mut io, &frame).unwrap();
        // 1 mainboard + (mode + 1) + (mode + 6) packets.
        assert_eq!(io.writes().len(), 1 + 2 + 7);
    }
}
