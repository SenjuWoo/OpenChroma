//! ENE DRAM lighting controllers on the SMBus (ASUS Aura DRAM firmware, used by many
//! RGB memory brands). Notes: docs/protocols/ene-dram.md.
//!
//! Safety rules (ADR-013):
//! * Only addresses 0x70-0x77 are ever discovered, with a plain read; SPD hub, PMIC and
//!   sensor addresses are refused by the bus itself.
//! * Nothing is written before the read-only signature check (registers 0xA0-0xAF read
//!   back 0x00-0x0F) and a firmware name from the known list.
//! * Volatile commands only: direct mode on/off and the 0x01 apply. Never 0xAA to the
//!   apply register (save to flash) and never the 0x80F8/0x80F9 address remap.

use super::smbus::Smbus;
use super::{Device, Fault};
use chroma_core::{DeviceInfo, DeviceSettings, Kind, PartInfo, Placement, Rgb};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// ENE DRAM drives its LEDs linearly, while keyboards and mice correct in firmware, so
/// mixed colours (lavender, sky blue, orange) wash out towards white on memory. The
/// brightest channel keeps its level (memory stays as bright as its own effects) and
/// the weaker channels follow this curve relative to it, which restores saturation.
const SATURATION_CURVE: f32 = 1.6;

/// One colour as sent to the controller, in its red, blue, green wire order.
fn to_wire([r, g, b]: Rgb) -> [u8; 3] {
    let peak = r.max(g).max(b);
    if peak == 0 {
        return [0; 3];
    }
    let shape = |c: u8| -> u8 {
        if c == peak || c == 0 {
            return c;
        }
        let ratio = f32::from(c) / f32::from(peak);
        // A lit channel stays lit, so dim mixes keep their hue.
        ((ratio.powf(SATURATION_CURVE) * f32::from(peak)).round() as u8).max(1)
    };
    [shape(r), shape(b), shape(g)]
}

pub const FIRST_ADDRESS: u8 = 0x70;
pub const LAST_ADDRESS: u8 = 0x77;

const REG_DEVICE_NAME: u16 = 0x1000;
const REG_CONFIG_TABLE: u16 = 0x1C00;
const CONFIG_LED_COUNT: u16 = 0x02;
const REG_DIRECT: u16 = 0x8020;
const REG_APPLY: u16 = 0x80A0;
const APPLY: u8 = 0x01;
const REG_COLORS_DIRECT_V2: u16 = 0x8100;
const MAX_LEDS: usize = 16;
/// LEDs per block write when the controller accepts long blocks (30 of the SMBus
/// block's 32 bytes).
const BLOCK_LEDS: usize = 10;
/// A block whose wire bytes all moved less than this since the last send waits (O1):
/// slow fades step by one or two units a frame, and each send costs bus time.
const SMALL_STEP: u8 = 4;
/// A block that changed by small steps only is still sent after this long, so a slow
/// fade never lags visibly and a still frame always lands exactly.
const SMALL_STEP_HOLD: Duration = Duration::from_millis(200);
/// An unchanged block is sent again after this long, so memory recovers by itself when
/// another program wrote its own colours.
const REFRESH: Duration = Duration::from_secs(4);

/// Firmware names whose direct colours live at 0x8100 (OpenRGB's "V2" register set).
/// Anything else is left alone rather than guessed.
const KNOWN_V2: [&str; 7] = [
    "AUDA0-E6K5-0101",
    "AUMA0-E6K5-0104",
    "AUMA0-E6K5-0105",
    "AUMA0-E6K5-0106",
    "AUMA0-E8K4-0101",
    "DIMM_LED-0102",
    "DIMM_LED-0103",
];

/// ENE register access over SMBus: the 16-bit register address is selected with a word
/// write to command 0x00 (high byte first on the wire), then read at 0x81, written at
/// 0x01, or block-written at 0x03.
struct Ene {
    bus: Arc<dyn Smbus>,
    address: u8,
}

impl Ene {
    fn select(&self, reg: u16) -> Result<(), Fault> {
        self.bus
            .write_word_data(self.address, 0x00, reg.swap_bytes())
    }

    // Each access holds the bus across the pointer select, so another SMBus user can
    // never move the pointer between the select and the data.
    fn read(&self, reg: u16) -> Result<u8, Fault> {
        let _hold = self.bus.hold()?;
        self.select(reg)?;
        self.bus.read_byte_data(self.address, 0x81)
    }

    fn write(&self, reg: u16, value: u8) -> Result<(), Fault> {
        debug_assert!(!(reg == REG_APPLY && value != APPLY), "never save to flash");
        let _hold = self.bus.hold()?;
        self.select(reg)?;
        self.bus.write_byte_data(self.address, 0x01, value)
    }

    fn write_block(&self, reg: u16, data: &[u8]) -> Result<(), Fault> {
        let _hold = self.bus.hold()?;
        self.select(reg)?;
        self.bus.write_block_data(self.address, 0x03, data)
    }
}

/// What discovery learned about one address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    /// Something answers and registers 0xA0-0xAF read back their own offset (the ENE
    /// signature).
    Present,
    Absent,
    /// A transfer timed out or failed part-way: look again later.
    Unsure,
    /// Another program holds the bus, so nothing can be asked right now.
    Busy,
}

/// Read-only look at one address.
pub fn presence(bus: &dyn Smbus, address: u8) -> Presence {
    // Nothing at the address and one lost transfer look alike, so ask twice.
    let answer = match bus.read_byte(address) {
        Err(Fault::Busy) => Err(Fault::Busy),
        Err(_) => bus.read_byte(address),
        ok => ok,
    };
    match answer {
        Ok(_) => {}
        Err(Fault::Busy) => return Presence::Busy,
        Err(Fault::Timeout) => return Presence::Unsure,
        Err(_) => return Presence::Absent,
    }
    for offset in 0u8..16 {
        match bus.read_byte_data(address, 0xA0 + offset) {
            Ok(value) if value == offset => {}
            Ok(_) => return Presence::Absent,
            Err(Fault::Busy) => return Presence::Busy,
            Err(_) => return Presence::Unsure,
        }
    }
    Presence::Present
}

pub struct EneDram {
    ene: Ene,
    key: String,
    /// 1-based position among the sticks found, by address.
    index: usize,
    firmware: String,
    leds: usize,
    /// Bytes last written per LED (after the gamma curve, wire order).
    last: Vec<u8>,
    /// When each block was last sent.
    sent: Vec<Instant>,
    force: bool,
    /// LEDs sent per block write: 1 (3-byte blocks, always safe) or more once
    /// [`EneDram::probe_long_blocks`] has read a long block back intact.
    per_block: usize,
}

impl EneDram {
    /// Positively identifies the controller without writing anything but the ENE
    /// register pointer.
    pub fn open(
        bus: Arc<dyn Smbus>,
        address: u8,
        index: usize,
        key: String,
    ) -> Result<Self, Fault> {
        if !(FIRST_ADDRESS..=LAST_ADDRESS).contains(&address) {
            return Err(Fault::Rejected("not a DRAM lighting address".into()));
        }
        // Signature: registers 0xA0..0xAF read back their own offset.
        for offset in 0u8..16 {
            let value = bus.read_byte_data(address, 0xA0 + offset)?;
            if value != offset {
                return Err(Fault::Rejected("no ENE signature".into()));
            }
        }
        let ene = Ene { bus, address };
        let mut name = Vec::with_capacity(16);
        for i in 0..16 {
            let c = ene.read(REG_DEVICE_NAME + i)?;
            if c == 0 {
                break;
            }
            name.push(c);
        }
        let firmware = String::from_utf8_lossy(&name).trim().to_string();
        if !KNOWN_V2.contains(&firmware.as_str()) {
            return Err(Fault::Rejected(format!(
                "ENE firmware '{firmware}' is not on the known list"
            )));
        }
        let leds = usize::from(ene.read(REG_CONFIG_TABLE + CONFIG_LED_COUNT)?);
        if leds == 0 || leds > MAX_LEDS {
            return Err(Fault::Rejected(format!("unexpected LED count {leds}")));
        }
        Ok(Self {
            ene,
            key,
            index,
            firmware,
            leds,
            last: Vec::new(),
            sent: Vec::new(),
            force: true,
            per_block: 1,
        })
    }

    /// Bus time, not CPU work, is what direct colours cost (the SMBus driver waits on
    /// the controller), so one long block per stick beats a pointer select plus a
    /// 3-byte block per LED. Some ENE firmware only takes 3-byte blocks, so a
    /// near-black test pattern is written in one block and read back; anything but an
    /// exact match keeps 3-byte blocks.
    fn probe_long_blocks(&mut self) -> usize {
        let leds = self.leds.min(BLOCK_LEDS);
        if leds < 2 {
            return 1;
        }
        let pattern: Vec<u8> = (1..=(leds * 3) as u8).collect();
        if self
            .ene
            .write_block(REG_COLORS_DIRECT_V2, &pattern)
            .is_err()
        {
            return 1;
        }
        let tail = (leds * 3 - 3) as u16;
        for i in 0..3u16 {
            match self.ene.read(REG_COLORS_DIRECT_V2 + tail + i) {
                Ok(v) if v == pattern[usize::from(tail + i)] => {}
                _ => return 1,
            }
        }
        leds
    }

    fn points(&self) -> Vec<[f32; 2]> {
        (0..self.leds)
            .map(|i| [0.5, (i as f32 + 0.5) / self.leds as f32])
            .collect()
    }
}

impl Device for EneDram {
    fn info(&self) -> DeviceInfo {
        let x = (0.80 + 0.025 * (self.index as f32 - 1.0)).min(0.98);
        DeviceInfo {
            experimental: false,
            key: self.key.clone(),
            model: "ene-dram".into(),
            name: format!("RGB memory {}", self.index),
            vendor: "DRAM".into(),
            kind: Kind::Memory,
            detail: format!(
                "SMBus 0x{:02X} · ENE firmware {} · {} LEDs",
                self.ene.address, self.firmware, self.leds
            ),
            parts: vec![PartInfo {
                key: "leds".into(),
                name: format!("Memory stick {}", self.index),
                kind: Kind::Memory,
                extent: [0.014, 0.17],
                home: Placement {
                    x,
                    y: 0.25,
                    scale: 1.0,
                    rotation: 0.0,
                },
                spread: [0.03, 0.06],
                points: self.points(),
                adjustable: false,
            }],
        }
    }

    fn configure(&mut self, _settings: &DeviceSettings) -> bool {
        false
    }

    fn init(&mut self) -> Result<(), Fault> {
        self.ene.write(REG_DIRECT, 0x01)?;
        self.ene.write(REG_APPLY, APPLY)?;
        self.per_block = self.probe_long_blocks();
        self.force = true;
        Ok(())
    }

    fn write(&mut self, frame: &[Rgb]) -> Result<(), Fault> {
        let result = self.write_at(frame, Instant::now());
        // A failed transfer may have left half a block: send everything next time.
        self.force |= result.is_err();
        result
    }

    /// The bus is shared with monitoring tools, and one lost transfer says nothing about
    /// the stick: every transfer stands on its own, so the next frame may simply try again.
    fn recovers(&self, fault: &Fault) -> bool {
        matches!(fault, Fault::Busy | Fault::Timeout | Fault::Io(_))
    }

    fn min_interval(&self) -> Duration {
        // 25 Hz: smooth for lighting effects, and the SMBus driver waits on the bus for
        // every byte, so this rate is most of memory lighting's CPU cost.
        Duration::from_millis(40)
    }

    fn release(&mut self) {
        // Back to the module's own effect (volatile).
        let _ = self.ene.write(REG_DIRECT, 0x00);
        let _ = self.ene.write(REG_APPLY, APPLY);
    }
}

impl EneDram {
    fn write_at(&mut self, frame: &[Rgb], now: Instant) -> Result<(), Fault> {
        if frame.len() != self.leds {
            return Err(Fault::Io(format!(
                "frame has {} colours, layout has {}",
                frame.len(),
                self.leds
            )));
        }
        // Direct colours hold until changed, so only blocks whose bytes differ after
        // the gamma curve go on the bus (dark-channel steps often round to the same
        // value). Wire order is red, blue, green.
        if self.force || self.last.len() != self.leds * 3 {
            self.last.clear();
            self.last.resize(self.leds * 3, 0);
            self.sent.clear();
            self.sent.resize(self.leds.div_ceil(self.per_block), now);
        }
        let mut bytes = [0u8; BLOCK_LEDS * 3];
        for (block, colors) in frame.chunks(self.per_block).enumerate() {
            let at = block * self.per_block * 3;
            let len = colors.len() * 3;
            for (i, &[r, g, b]) in colors.iter().enumerate() {
                bytes[i * 3..i * 3 + 3].copy_from_slice(&to_wire([r, g, b]));
            }
            if !self.force {
                let step = self.last[at..at + len]
                    .iter()
                    .zip(&bytes[..len])
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap_or(0);
                let age = now.saturating_duration_since(self.sent[block]);
                let wait = match step {
                    0 => REFRESH,
                    1..SMALL_STEP => SMALL_STEP_HOLD,
                    _ => Duration::ZERO,
                };
                if age < wait {
                    continue;
                }
            }
            self.ene
                .write_block(REG_COLORS_DIRECT_V2 + at as u16, &bytes[..len])?;
            self.last[at..at + len].copy_from_slice(&bytes[..len]);
            self.sent[block] = now;
        }
        self.force = false;
        Ok(())
    }
}

#[cfg(test)]
pub mod fake {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// An ENE controller simulated at the register level, recording every transfer.
    pub struct FakeEne {
        pub address: u8,
        pub name: &'static str,
        pub leds: u8,
        pub signature: bool,
        /// Longest block the simulated firmware stores; longer ones keep only this many
        /// bytes (one worst case for old firmware).
        pub max_block: usize,
        failing: Mutex<Option<Fault>>,
        state: Mutex<State>,
    }

    #[derive(Default)]
    pub struct State {
        pointer: u16,
        pub regs: HashMap<u16, u8>,
        pub log: Vec<String>,
    }

    impl FakeEne {
        pub fn new(address: u8, name: &'static str, leds: u8) -> Self {
            Self {
                address,
                name,
                leds,
                signature: true,
                max_block: 32,
                failing: Mutex::default(),
                state: Mutex::default(),
            }
        }

        pub fn log(&self) -> Vec<String> {
            self.state.lock().unwrap().log.clone()
        }

        pub fn reg(&self, reg: u16) -> u8 {
            *self.state.lock().unwrap().regs.get(&reg).unwrap_or(&0)
        }

        /// Makes every transfer fail with `fault` until cleared.
        pub fn fail(&self, fault: Option<Fault>) {
            *self.failing.lock().unwrap() = fault;
        }

        /// Another program writing a register.
        pub fn set_reg(&self, reg: u16, value: u8) {
            self.state.lock().unwrap().regs.insert(reg, value);
        }

        fn check(&self, address: u8) -> Result<(), Fault> {
            assert!(!super::super::smbus::is_protected(address));
            if let Some(fault) = self.failing.lock().unwrap().clone() {
                return Err(fault);
            }
            if address == self.address {
                Ok(())
            } else {
                Err(Fault::Io("no ack".into()))
            }
        }

        fn ene_read(&self, reg: u16) -> u8 {
            if (REG_DEVICE_NAME..REG_DEVICE_NAME + 16).contains(&reg) {
                return *self
                    .name
                    .as_bytes()
                    .get(usize::from(reg - REG_DEVICE_NAME))
                    .unwrap_or(&0);
            }
            if reg == REG_CONFIG_TABLE + CONFIG_LED_COUNT {
                return self.leds;
            }
            self.reg(reg)
        }
    }

    impl Smbus for FakeEne {
        fn read_byte(&self, address: u8) -> Result<u8, Fault> {
            self.check(address)?;
            Ok(0xFF)
        }
        fn read_byte_data(&self, address: u8, command: u8) -> Result<u8, Fault> {
            self.check(address)?;
            match command {
                0xA0..=0xAF if self.signature => Ok(command - 0xA0),
                0x81 => {
                    let pointer = self.state.lock().unwrap().pointer;
                    Ok(self.ene_read(pointer))
                }
                _ => Ok(0xFF),
            }
        }
        fn write_byte_data(&self, address: u8, command: u8, value: u8) -> Result<(), Fault> {
            self.check(address)?;
            assert_eq!(command, 0x01);
            let mut s = self.state.lock().unwrap();
            let reg = s.pointer;
            s.regs.insert(reg, value);
            s.log.push(format!("w {reg:04X}={value:02X}"));
            Ok(())
        }
        fn write_word_data(&self, address: u8, command: u8, value: u16) -> Result<(), Fault> {
            self.check(address)?;
            assert_eq!(command, 0x00);
            self.state.lock().unwrap().pointer = value.swap_bytes();
            Ok(())
        }
        fn write_block_data(&self, address: u8, command: u8, data: &[u8]) -> Result<(), Fault> {
            self.check(address)?;
            assert_eq!(command, 0x03);
            let mut s = self.state.lock().unwrap();
            let reg = s.pointer;
            for (i, &b) in data.iter().take(self.max_block).enumerate() {
                s.regs.insert(reg + i as u16, b);
            }
            s.log.push(format!("b {reg:04X}={data:02X?}"));
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeEne;
    use super::*;

    fn open(fake: &Arc<FakeEne>) -> Result<EneDram, Fault> {
        EneDram::open(fake.clone(), fake.address, 1, "ene-dram#71".into())
    }

    #[test]
    fn identifies_known_firmware_without_writing_registers() {
        let fake = Arc::new(FakeEne::new(0x71, "AUDA0-E6K5-0101", 8));
        let dram = open(&fake).unwrap();
        assert_eq!(dram.info().led_count(), 8);
        assert!(dram.info().detail.contains("AUDA0-E6K5-0101"));
        assert!(fake.log().is_empty(), "probe wrote {:?}", fake.log());
    }

    #[test]
    fn rejects_missing_signature_unknown_firmware_and_bad_counts() {
        let mut no_sig = FakeEne::new(0x71, "AUDA0-E6K5-0101", 8);
        no_sig.signature = false;
        assert!(matches!(open(&Arc::new(no_sig)), Err(Fault::Rejected(_))));
        let unknown = Arc::new(FakeEne::new(0x71, "SOMETHING-ELSE", 8));
        assert!(matches!(open(&unknown), Err(Fault::Rejected(_))));
        let zero = Arc::new(FakeEne::new(0x71, "AUDA0-E6K5-0101", 0));
        assert!(matches!(open(&zero), Err(Fault::Rejected(_))));
        assert!(unknown.log().is_empty() && zero.log().is_empty());
        let outside = Arc::new(FakeEne::new(0x50, "AUDA0-E6K5-0101", 8));
        assert!(matches!(open(&outside), Err(Fault::Rejected(_))));
    }

    #[test]
    fn direct_mode_writes_rbg_blocks_and_only_changed_leds() {
        let mut short = FakeEne::new(0x73, "AUDA0-E6K5-0101", 8);
        short.max_block = 3;
        let fake = Arc::new(short);
        let mut dram = EneDram::open(fake.clone(), 0x73, 2, "ene-dram#73".into()).unwrap();
        dram.init().unwrap();
        assert_eq!(fake.reg(REG_DIRECT), 1);
        assert_eq!(fake.reg(REG_APPLY), APPLY);
        let mut frame = vec![[0u8, 0, 0]; 8];
        frame[0] = [10, 20, 30];
        dram.write(&frame).unwrap();
        assert_eq!(
            [fake.reg(0x8100), fake.reg(0x8101), fake.reg(0x8102)],
            to_wire([10, 20, 30])
        );
        let writes = fake.log().len();
        assert_eq!(
            writes,
            2 + 1 + 8,
            "init, the failed long-block probe, then every LED on the first frame"
        );
        frame[7] = [100, 150, 200];
        dram.write(&frame).unwrap();
        assert_eq!(fake.log().len(), writes + 1, "only the changed LED");
        assert_eq!(fake.reg(0x8100 + 21), to_wire([100, 150, 200])[0]);
        dram.write(&frame).unwrap();
        assert_eq!(
            fake.log().len(),
            writes + 1,
            "unchanged frame sends nothing"
        );
        dram.release();
        assert_eq!(fake.reg(REG_DIRECT), 0);
        assert!(
            fake.log().iter().all(|l| !l.contains("80A0=AA")),
            "never saves to flash"
        );
        assert!(dram.write(&frame[..3]).is_err());
    }

    #[test]
    fn small_steps_wait_until_held_then_land_exactly() {
        let fake = Arc::new(FakeEne::new(0x71, "AUDA0-E6K5-0101", 8));
        let mut dram = EneDram::open(fake.clone(), 0x71, 1, "ene-dram#71".into()).unwrap();
        dram.init().unwrap();
        let t0 = Instant::now();
        let mut frame = vec![[120u8, 60, 200]; 8];
        dram.write_at(&frame, t0).unwrap();
        let after_first = fake.log().len();
        // A one-unit fade step: held back.
        frame[0] = [121, 60, 200];
        dram.write_at(&frame, t0 + Duration::from_millis(40))
            .unwrap();
        assert_eq!(fake.log().len(), after_first, "small step waits");
        // Still small, but held long enough: sent, and exact.
        frame[0] = [122, 60, 200];
        dram.write_at(&frame, t0 + SMALL_STEP_HOLD).unwrap();
        assert_eq!(fake.log().len(), after_first + 1, "sent once held");
        assert_eq!(fake.reg(0x8100), to_wire([122, 60, 200])[0]);
        // A big jump goes out at once.
        frame[0] = [10, 200, 30];
        dram.write_at(&frame, t0 + SMALL_STEP_HOLD + Duration::from_millis(40))
            .unwrap();
        assert_eq!(fake.log().len(), after_first + 2, "big step at once");
        // Identical frames wait for the refresh, which repairs what others wrote.
        let sent = t0 + SMALL_STEP_HOLD + Duration::from_millis(40);
        dram.write_at(&frame, sent + REFRESH / 2).unwrap();
        assert_eq!(fake.log().len(), after_first + 2);
        fake.set_reg(0x8100, 0xEE);
        dram.write_at(&frame, sent + REFRESH).unwrap();
        assert_eq!(fake.log().len(), after_first + 3);
        assert_eq!(fake.reg(0x8100), to_wire([10, 200, 30])[0]);
    }

    #[test]
    fn a_failed_transfer_keeps_the_stick_and_sends_everything_again() {
        let fake = Arc::new(FakeEne::new(0x71, "AUDA0-E6K5-0101", 8));
        let mut dram = open(&fake).unwrap();
        dram.init().unwrap();
        let frame = vec![[10u8, 20, 30]; 8];
        dram.write(&frame).unwrap();
        for fault in [Fault::Busy, Fault::Timeout, Fault::Io("x".into())] {
            assert!(dram.recovers(&fault), "{fault}");
            fake.fail(Some(fault.clone()));
            assert_eq!(dram.write(&[[90, 90, 90]; 8]), Err(fault));
            fake.fail(None);
            let before = fake.log().len();
            // Back to the colours from before the fault: still sent, since the failed
            // transfer may have changed them.
            dram.write(&frame).unwrap();
            assert_eq!(fake.log().len(), before + 1);
        }
        assert!(!dram.recovers(&Fault::Gone));
        assert!(!dram.recovers(&Fault::Rejected("x".into())));
    }

    #[test]
    fn presence_tells_absent_from_busy() {
        let fake = FakeEne::new(0x71, "AUDA0-E6K5-0101", 8);
        assert_eq!(presence(&fake, 0x71), Presence::Present);
        assert_eq!(presence(&fake, 0x70), Presence::Absent, "nobody answers");
        let mut other = FakeEne::new(0x71, "AUDA0-E6K5-0101", 8);
        other.signature = false;
        assert_eq!(presence(&other, 0x71), Presence::Absent, "another chip");
        fake.fail(Some(Fault::Busy));
        assert_eq!(presence(&fake, 0x71), Presence::Busy);
        fake.fail(Some(Fault::Timeout));
        assert_eq!(presence(&fake, 0x71), Presence::Unsure);
        fake.fail(None);
        assert_eq!(presence(&fake, 0x71), Presence::Present);
    }

    #[test]
    fn long_blocks_are_used_only_after_reading_one_back() {
        let fake = Arc::new(FakeEne::new(0x71, "AUDA0-E6K5-0101", 8));
        let mut dram = open(&fake).unwrap();
        dram.init().unwrap();
        assert_eq!(dram.per_block, 8);
        let mut frame: Vec<Rgb> = (0..8u8).map(|i| [i, 100 + i, 200 + i]).collect();
        dram.write(&frame).unwrap();
        let log = fake.log();
        assert_eq!(log.len(), 2 + 1 + 1, "init, probe, one block for the stick");
        for i in 0..8u16 {
            let at = 0x8100 + 3 * i;
            let n = i as u8;
            assert_eq!(
                [fake.reg(at), fake.reg(at + 1), fake.reg(at + 2)],
                to_wire([n, 100 + n, 200 + n])
            );
        }
        dram.write(&frame).unwrap();
        assert_eq!(fake.log().len(), 4, "unchanged frame sends nothing");
        frame[3] = [9, 9, 9];
        dram.write(&frame).unwrap();
        assert_eq!(fake.log().len(), 5);
    }

    #[test]
    fn saturation_curve_keeps_brightness_and_deepens_mixes() {
        assert_eq!(to_wire([0, 0, 0]), [0, 0, 0]);
        // Pure and white colours pass unchanged (wire order R, B, G).
        assert_eq!(to_wire([255, 0, 0]), [255, 0, 0]);
        assert_eq!(to_wire([0, 0, 184]), [0, 184, 0]);
        assert_eq!(to_wire([200, 200, 200]), [200, 200, 200]);
        // Lavender at 72% brightness keeps its blue level; green and red drop well down.
        let [r, b, g] = to_wire([108, 66, 184]);
        assert_eq!(b, 184, "brightest channel keeps its level");
        assert!(u32::from(g) * 5 < u32::from(b), "green {g} vs blue {b}");
        assert!(r > g, "the violet tint stays: red {r} green {g}");
        assert_eq!(to_wire([1, 0, 255])[0], 1, "a lit channel stays lit");
        let mut previous = 0;
        for c in 0..=200u8 {
            let red = to_wire([c, 0, 200])[0];
            assert!(red >= previous, "monotonic at {c}");
            previous = red;
        }
    }
}
