//! Device registry and protocol families (docs/DECISIONS.md ADR-005).
//!
//! CONTRACT (fixed; the runtime in `main.rs`/`runtime.rs` is written against it):
//!
//! * [`scan`] enumerates HID interfaces and matches them against the descriptor table.
//!   It performs no I/O to any device.
//! * [`Candidate::open`] opens the handle and runs the protocol's read-only `probe`.
//!   Nothing is written to a device before `probe` positively identifies it.
//! * [`Device::init`] enters volatile direct mode; the runtime calls it after `open`,
//!   after every reopen and after system resume.
//! * [`Device::write`] sends one frame. `frame.len()` always equals
//!   `self.info().led_count()`.
//! * [`Device::configure`] applies user settings that change the layout (ARGB strip
//!   lengths) and returns true when `info()` changed.
//! * Errors are typed [`Fault`]s. After a fault the runtime drops the device and reopens
//!   with backoff; a HID handle is never reused. Only a device that says it
//!   [`Device::recovers`] (memory on the shared SMBus) is tried again in place first.
//!
//! Layout: one [`Descriptor`] row per supported model (ids, HID selector, protocol
//! family with its static layout). A family turns the row into a [`Protocol`], which
//! only ever talks to an [`io::Io`]. Protocol notes live in `docs/protocols/`.
//!
//! Any HID collection with usage page 0x59 and usage 0x01 (LampArray) is also matched,
//! for any VID and PID, and driven by the generic `lamparray` driver (ADR-023), unless
//! the device has an active native row: then only the native driver drives it.
//! Experimental rows (a second table, `experimental::ROWS`) are matched only with
//! [`ScanOptions::experimental`] (ADR-024). Verified rows are consulted first and no
//! experimental row shares a VID:PID with a verified one.

pub mod asus_atk;
mod asus_aura;
mod asus_keyboard;
mod ene_dram;
mod experimental;
pub mod io;
mod lamparray;
mod logitech;
mod razer;
pub mod smbus;

use chroma_core::{DeviceInfo, DeviceSettings, Kind, PartInfo, Placement, Rgb};
use hidapi::HidApi;
use io::{HidIo, Io, MockIo};
use std::{
    ffi::CString,
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The device disappeared (unplugged, suspended).
    Gone,
    /// Another program holds the device exclusively (sharing violation).
    Busy,
    /// A read or write did not complete in time.
    Timeout,
    /// The device did not identify as the expected model or refused a command.
    Rejected(String),
    /// Any other I/O failure, with a path-free message.
    Io(String),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::Gone => write!(f, "disconnected"),
            Fault::Busy => write!(f, "in use by another program"),
            Fault::Timeout => write!(f, "did not respond in time"),
            Fault::Rejected(why) => write!(f, "not accepted: {why}"),
            Fault::Io(why) => write!(f, "{why}"),
        }
    }
}

/// How a device's packets are delivered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IoMode {
    /// Real hardware.
    Hardware,
    /// Packets are formatted and logged but never sent (`--dry-run`).
    DryRun,
}

/// A matched, not yet opened lighting endpoint.
#[derive(Clone)]
pub struct Candidate {
    /// Stable settings key: model id plus instance suffix, e.g. `razer-basilisk-v3#1a2b`.
    pub key: String,
    /// Human-readable model name.
    pub name: String,
    source: Source,
}

#[derive(Clone)]
enum Source {
    Hid {
        descriptor: &'static Descriptor,
        /// HID interface path. Never printed or put into any message.
        path: CString,
        /// hidapi context from the scan, with its device list emptied.
        api: Arc<HidApi>,
    },
    /// A HID LampArray collection without a native row (ADR-023).
    LampArray {
        /// HID interface path. Never printed or put into any message.
        path: CString,
        api: Arc<HidApi>,
        vid: u16,
        pid: u16,
        vendor: String,
    },
    /// An SMBus address that answered a plain read during discovery (ADR-013).
    Dram {
        bus: Arc<smbus::Pawn>,
        address: u8,
        index: usize,
    },
}

impl fmt::Debug for Candidate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Candidate")
            .field("key", &self.key)
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

pub trait Device: Send {
    /// Current layout and identity.
    fn info(&self) -> DeviceInfo;
    /// Applies layout-affecting settings; returns true when `info()` changed.
    fn configure(&mut self, settings: &DeviceSettings) -> bool;
    /// Enters volatile direct/software mode.
    fn init(&mut self) -> Result<(), Fault>;
    /// Sends one complete frame in wire order.
    fn write(&mut self, frame: &[Rgb]) -> Result<(), Fault>;
    /// Shortest sensible time between frames for this device.
    fn min_interval(&self) -> Duration;
    /// Whether [`Device::write`] may simply be tried again after `fault` on the same
    /// handle. False for HID: a handle is never reused after a fault.
    fn recovers(&self, _fault: &Fault) -> bool {
        false
    }
    /// Best-effort hand-back to firmware lighting on shutdown, where a known sequence exists.
    fn release(&mut self) {}
}

/// What a scan may offer beyond the verified, on-by-default families.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScanOptions {
    /// Offer experimental (untested on real hardware) rows (ADR-024).
    pub experimental: bool,
}

/// Enumerates supported lighting endpoints without touching them. In dry-run nothing is
/// sent to the SMBus at all, so memory lighting is left out.
pub fn scan(mode: IoMode, options: ScanOptions) -> Result<Vec<Candidate>, String> {
    let mut api = HidApi::new()
        .map_err(|error| format!("HID enumeration: {}", io::fault("enumerate", error)))?;
    let nodes: Vec<Node> = api.device_list().map(Node::from_info).collect();
    // Keep only the context; opening by path does not need the cached list.
    let _ = api.reset_devices();
    let api = Arc::new(api);
    let mut candidates: Vec<Candidate> = select_in(&TABLES, nodes, options)
        .into_iter()
        .filter_map(|(pick, node)| match pick {
            Pick::Native(descriptor) => Some(Candidate {
                key: instance_key(descriptor.model, &node.path.to_string_lossy()),
                name: descriptor.name.to_owned(),
                source: Source::Hid {
                    descriptor,
                    path: node.path,
                    api: Arc::clone(&api),
                },
            }),
            Pick::LampArray => Some(Candidate {
                key: instance_key(
                    &lamparray_model(node.vid, node.pid),
                    &node.path.to_string_lossy(),
                ),
                name: node.product_name(),
                source: Source::LampArray {
                    path: node.path,
                    api: Arc::clone(&api),
                    vid: node.vid,
                    pid: node.pid,
                    vendor: node.vendor,
                },
            }),
            Pick::HandledNatively(_) | Pick::OtherLighting => None,
        })
        .collect();
    if mode == IoMode::Hardware {
        candidates.extend(dram_candidates());
    }
    candidates.sort_by(|a, b| a.key.cmp(&b.key));
    candidates.dedup_by(|a, b| a.key == b.key);
    Ok(candidates)
}

/// Every HID collection on the Lighting and Illumination page (0x59), one line each,
/// for `--probe`. Enumeration only: no device is opened.
pub fn lamparray_nodes(options: ScanOptions) -> Vec<String> {
    let Ok(api) = HidApi::new() else {
        return vec!["HID LampArray nodes: enumeration failed".into()];
    };
    let nodes: Vec<Node> = api.device_list().map(Node::from_info).collect();
    let picks = select_in(&TABLES, nodes, options);
    let mut lines = vec![format!(
        "HID LampArray nodes (usage page 0x59): {}",
        picks
            .iter()
            .filter(|(_, node)| node.usage_page == lamparray::descriptor::PAGE)
            .count()
    )];
    for (pick, node) in picks {
        if node.usage_page != lamparray::descriptor::PAGE {
            continue;
        }
        lines.push(format!(
            "  {:04X}:{:04X} \"{}\" usage 0x{:04X}: {}",
            node.vid,
            node.pid,
            node.product_name(),
            node.usage,
            describe(pick, &node)
        ));
    }
    lines
}

/// What `--probe` says about one page-0x59 collection.
fn describe(pick: Pick, node: &Node) -> String {
    match pick {
        Pick::Native(descriptor) | Pick::HandledNatively(descriptor) => {
            format!("handled by the native driver ({})", descriptor.name)
        }
        Pick::LampArray => format!(
            "LampArray candidate {}",
            instance_key(
                &lamparray_model(node.vid, node.pid),
                &node.path.to_string_lossy()
            )
        ),
        Pick::OtherLighting => "not a LampArray top-level collection".into(),
    }
}

fn lamparray_model(vid: u16, pid: u16) -> String {
    format!("lamparray-{vid:04x}-{pid:04x}")
}

/// One enumerated HID collection.
#[derive(Clone, Debug)]
pub(crate) struct Node {
    pub vid: u16,
    pub pid: u16,
    pub interface: i32,
    pub usage_page: u16,
    pub usage: u16,
    pub path: CString,
    pub product: String,
    pub vendor: String,
}

impl Node {
    fn from_info(info: &hidapi::DeviceInfo) -> Self {
        Self {
            vid: info.vendor_id(),
            pid: info.product_id(),
            interface: info.interface_number(),
            usage_page: info.usage_page(),
            usage: info.usage(),
            path: info.path().to_owned(),
            product: info.product_string().unwrap_or_default().trim().to_owned(),
            vendor: info
                .manufacturer_string()
                .unwrap_or_default()
                .trim()
                .to_owned(),
        }
    }

    fn product_name(&self) -> String {
        if self.product.is_empty() {
            format!("LampArray {:04X}:{:04X}", self.vid, self.pid)
        } else {
            self.product.clone()
        }
    }
}

/// What a scan does with one HID collection.
#[derive(Clone, Copy)]
pub(crate) enum Pick {
    /// Matches an active descriptor row.
    Native(&'static Descriptor),
    /// A LampArray collection driven by the generic driver.
    LampArray,
    /// A LampArray collection of a device that an active native row drives.
    HandledNatively(&'static Descriptor),
    /// Another collection on page 0x59 (listed by `--probe` only).
    OtherLighting,
}

/// The descriptor tables in lookup order: verified rows first, then experimental ones.
pub(crate) static TABLES: [&[Descriptor]; 2] = [&DESCRIPTORS, &experimental::ROWS];

/// Matches enumerated collections against one `table` (ADR-005, ADR-023, ADR-024).
#[cfg(test)]
pub(crate) fn select(
    table: &'static [Descriptor],
    nodes: Vec<Node>,
    options: ScanOptions,
) -> Vec<(Pick, Node)> {
    select_in(&[table], nodes, options)
}

/// Matches enumerated collections against `tables`, in order (ADR-005, ADR-023,
/// ADR-024). Rows of the experimental tier take part only with `options.experimental`.
/// A LampArray collection is offered only when no active row has its VID and PID, so a
/// device is never driven twice. Collections that match nothing are dropped.
pub(crate) fn select_in(
    tables: &[&'static [Descriptor]],
    nodes: Vec<Node>,
    options: ScanOptions,
) -> Vec<(Pick, Node)> {
    let active = |d: &&'static Descriptor| d.tier == Tier::Verified || options.experimental;
    let rows = || tables.iter().flat_map(|table| table.iter()).filter(active);
    nodes
        .into_iter()
        .filter_map(|node| {
            let row = rows().find(|d| d.selects(&node));
            let pick = if let Some(descriptor) = row {
                Pick::Native(descriptor)
            } else if node.usage_page == lamparray::descriptor::PAGE {
                let native = rows().find(|d| (d.vid, d.pid) == (node.vid, node.pid));
                match native {
                    Some(descriptor) => Pick::HandledNatively(descriptor),
                    None if node.usage == lamparray::descriptor::usage::LAMP_ARRAY => {
                        Pick::LampArray
                    }
                    None => Pick::OtherLighting,
                }
            } else {
                return None;
            };
            Some((pick, node))
        })
        .collect()
}

impl Candidate {
    /// Opens the endpoint and positively identifies it (read-only probe).
    pub fn open(&self, mode: IoMode) -> Result<Box<dyn Device>, Fault> {
        match &self.source {
            Source::Hid { .. } | Source::LampArray { .. } => Ok(Box::new(self.connect(mode)?)),
            Source::Dram { .. } if mode != IoMode::Hardware => Err(Fault::Rejected(
                "memory lighting is not simulated in dry-run".into(),
            )),
            Source::Dram {
                bus,
                address,
                index,
            } => Ok(Box::new(ene_dram::EneDram::open(
                bus.clone(),
                *address,
                *index,
                self.key.clone(),
            )?)),
        }
    }

    fn connect(&self, mode: IoMode) -> Result<Lighting, Fault> {
        if let Source::LampArray {
            path,
            api,
            vid,
            pid,
            vendor,
        } = &self.source
        {
            return self.connect_lamparray(mode, path, api, (*vid, *pid), vendor);
        }
        let Source::Hid {
            descriptor,
            path,
            api,
        } = &self.source
        else {
            return Err(Fault::Rejected("not a HID device".into()));
        };
        let mut protocol = descriptor.family.build();
        let (io, summary): (Box<dyn Io>, String) = match mode {
            IoMode::Hardware => {
                let mut io = HidIo::open(api, path)?;
                let summary = protocol.probe(&mut io)?;
                (Box::new(io), summary)
            }
            IoMode::DryRun => (Box::new(MockIo::dry_run(&self.key)), protocol.assume()),
        };
        Ok(Lighting::new(
            descriptor,
            self.key.clone(),
            io,
            protocol,
            summary,
        ))
    }

    /// Opens a LampArray collection and reads its layout (ADR-023). The dry run opens
    /// nothing and assumes the reference layout.
    fn connect_lamparray(
        &self,
        mode: IoMode,
        path: &CString,
        api: &HidApi,
        (vid, pid): (u16, u16),
        vendor: &str,
    ) -> Result<Lighting, Fault> {
        let mut protocol = lamparray::LampArray::new();
        let (io, summary): (Box<dyn Io>, String) = match mode {
            IoMode::Hardware => {
                let mut io = HidIo::open(api, path)?;
                let summary = protocol.probe(&mut io)?;
                (Box::new(io), summary)
            }
            IoMode::DryRun => (Box::new(MockIo::dry_run(&self.key)), protocol.assume()),
        };
        let identity = Identity {
            model: lamparray_model(vid, pid),
            name: self.name.clone(),
            vendor: if vendor.is_empty() {
                "HID LampArray".to_owned()
            } else {
                vendor.to_owned()
            },
            kind: protocol.kind(),
            experimental: false,
            detail: format!(
                "HID LampArray {vid:04X}:{pid:04X} · {} lamps",
                protocol.lamp_count()
            ),
        };
        Ok(Lighting::with_identity(
            identity,
            self.key.clone(),
            io,
            Box::new(protocol),
            summary,
        ))
    }
}

/// What discovery knows about the memory lighting addresses. Memory does not hot-plug, so
/// an answer is final; an address the bus was too busy to ask is asked again next scan.
#[derive(Debug)]
struct MemoryMap {
    found: Vec<u8>,
    /// Addresses without a final answer, with how often a look came back unsure.
    unsure: Vec<(u8, u8)>,
    looked: Option<Instant>,
}

impl MemoryMap {
    /// Unsure looks after which an address counts as absent.
    const LOOKS: u8 = 3;
    /// Scans for other devices come faster than a bus recovers; they do not look again.
    const PAUSE: Duration = Duration::from_secs(4);

    fn new() -> Self {
        Self {
            found: Vec::new(),
            unsure: (ene_dram::FIRST_ADDRESS..=ene_dram::LAST_ADDRESS)
                .map(|address| (address, 0))
                .collect(),
            looked: None,
        }
    }

    /// Asks given-up addresses again at the next look: those above the last stick, so the
    /// sticks already in use stay listed with their numbers.
    fn start_over(&mut self) {
        let found = std::mem::take(&mut self.found);
        let above = found.last().copied().unwrap_or(0);
        let waiting = std::mem::replace(self, Self::new()).unsure;
        self.unsure
            .retain(|&(a, _)| a > above || waiting.iter().any(|&(w, _)| w == a));
        self.found = found;
    }

    fn look(&mut self, bus: &dyn smbus::Smbus, now: Instant) {
        use ene_dram::Presence;
        if self
            .looked
            .is_some_and(|at| now.duration_since(at) < Self::PAUSE)
        {
            return;
        }
        self.looked = Some(now);
        let mut busy = false;
        for (address, looks) in std::mem::take(&mut self.unsure) {
            // A held bus makes every transfer wait: ask the rest next time.
            if busy {
                self.unsure.push((address, looks));
                continue;
            }
            match ene_dram::presence(bus, address) {
                Presence::Present => self.found.push(address),
                Presence::Absent => {}
                Presence::Unsure if looks + 1 < Self::LOOKS => {
                    self.unsure.push((address, looks + 1))
                }
                Presence::Unsure => {}
                Presence::Busy => {
                    busy = true;
                    self.unsure.push((address, looks));
                }
            }
        }
        self.found.sort_unstable();
    }

    /// Sticks found, with their 1-based position. One above an unanswered address waits
    /// for that answer, because its number depends on it.
    fn sticks(&self) -> impl Iterator<Item = (usize, u8)> + '_ {
        self.found
            .iter()
            .enumerate()
            .take_while(|&(_, &address)| self.unsure.iter().all(|&(a, _)| a > address))
            .map(|(i, &address)| (i + 1, address))
    }
}

/// Set while a scan could not finish looking for memory (bus busy, driver starting).
static MEMORY_PENDING: AtomicBool = AtomicBool::new(false);

/// Whether another scan may still find memory the last one could not ask about.
pub fn memory_pending() -> bool {
    MEMORY_PENDING.load(Ordering::Relaxed)
}

static MEMORY: Mutex<Option<MemoryMap>> = Mutex::new(None);

/// Asks addresses given up on again at the next scan (device change, resume).
pub fn look_for_memory_again() {
    let mut slot = MEMORY.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = slot.as_mut() {
        map.start_over();
    }
}

/// DRAM lighting controllers on the SMBus. Discovery is read-only (presence plus the ENE
/// signature at 0x70-0x77). Empty when PawnIO is unavailable.
fn dram_candidates() -> Vec<Candidate> {
    let bus = match smbus::Pawn::shared() {
        Ok(bus) => bus,
        Err(why) => {
            let retry = matches!(why, smbus::BusError::Transient(_));
            MEMORY_PENDING.store(retry, Ordering::Relaxed);
            return Vec::new();
        }
    };
    let mut slot = MEMORY.lock().unwrap_or_else(|e| e.into_inner());
    let map = slot.get_or_insert_with(MemoryMap::new);
    map.look(bus.as_ref(), Instant::now());
    MEMORY_PENDING.store(!map.unsure.is_empty(), Ordering::Relaxed);
    map.sticks()
        .map(|(index, address)| Candidate {
            key: format!("ene-dram#{address:02x}"),
            name: format!("RGB memory {index}"),
            source: Source::Dram {
                bus: bus.clone(),
                address,
                index,
            },
        })
        .collect()
}

/// The memory-lighting bus: its identity, or why it is unavailable.
pub fn memory_bus() -> Result<String, smbus::BusError> {
    smbus::Pawn::shared().map(|bus| bus.identity.clone())
}

// ---------------------------------------------------------------------------------
// Descriptor table

/// One supported model: identity, HID selector and protocol family with its layout.
pub(crate) struct Descriptor {
    /// Model id, also the prefix of the settings key.
    pub model: &'static str,
    pub name: &'static str,
    pub vendor: &'static str,
    pub kind: Kind,
    pub vid: u16,
    pub pid: u16,
    /// USB interface number (`MI_xx`).
    pub interface: i32,
    pub usage_page: u16,
    pub usage: u16,
    pub family: Family,
    /// Verified rows are on by default; experimental ones need the switch (ADR-024).
    pub tier: Tier,
}

/// `Descriptor::interface` value that accepts any interface number (experimental rows
/// whose source registers the device without one).
pub(crate) const ANY_INTERFACE: i32 = i32::MIN;
/// `Descriptor::usage_page` value that accepts any vendor-defined collection (usage page
/// 0xFF00..=0xFFFF, any usage). Page 0 is "undefined" in HID and never a real top-level
/// collection, so it cannot collide with an exact selector.
pub(crate) const ANY_VENDOR_PAGE: u16 = 0x0000;

impl Descriptor {
    /// Whether this row selects `node`. Verified rows use exact selectors only.
    fn selects(&self, node: &Node) -> bool {
        let interface = self.interface == ANY_INTERFACE || self.interface == node.interface;
        let collection = if self.usage_page == ANY_VENDOR_PAGE {
            node.usage_page >= 0xff00
        } else {
            (self.usage_page, self.usage) == (node.usage_page, node.usage)
        };
        (self.vid, self.pid) == (node.vid, node.pid) && interface && collection
    }
}

/// Whether a row was driven on real hardware by this project (ADR-024).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Tier {
    Verified,
    Experimental,
}

/// Protocol family constructor together with the model's static layout.
pub(crate) enum Family {
    LogitechSpeakers(&'static logitech::SpeakerLayout),
    /// Logitech HID++ 2.0 colour LED effects (0x8070), zones read from the device
    /// (experimental rows).
    LogitechColorLed(&'static logitech::ColorLedLayout),
    /// The verified one-row Razer matrix (Basilisk V3).
    RazerMouse(&'static razer::MouseLayout),
    /// Razer extended matrix with transaction id and matrix size per row (experimental
    /// rows; the same driver as `RazerMouse`).
    RazerMatrix(&'static razer::MatrixLayout),
    AsusKeyboard(&'static asus_keyboard::KeyboardLayout),
    AsusAura(&'static asus_aura::AuraLayout),
}

impl Family {
    fn build(&self) -> Box<dyn Protocol> {
        match *self {
            Family::LogitechSpeakers(layout) => Box::new(logitech::Speakers::new(layout)),
            Family::LogitechColorLed(layout) => Box::new(logitech::ColorLed::new(layout)),
            Family::RazerMouse(layout) => Box::new(razer::Mouse::new(layout)),
            Family::RazerMatrix(layout) => Box::new(razer::Matrix::new(layout)),
            Family::AsusKeyboard(layout) => Box::new(asus_keyboard::Keyboard::new(layout)),
            Family::AsusAura(layout) => Box::new(asus_aura::Aura::new(layout)),
        }
    }
}

pub(crate) static DESCRIPTORS: [Descriptor; 4] = [
    Descriptor {
        model: "logitech-g560",
        name: "Logitech G560",
        vendor: "Logitech",
        kind: Kind::Speaker,
        vid: 0x046d,
        pid: 0x0a78,
        interface: 2,
        usage_page: 0xff43,
        usage: 0x0202,
        family: Family::LogitechSpeakers(&logitech::G560),
        tier: Tier::Verified,
    },
    Descriptor {
        model: "razer-basilisk-v3",
        name: "Razer Basilisk V3",
        vendor: "Razer",
        kind: Kind::Mouse,
        vid: 0x1532,
        pid: 0x0099,
        interface: 3,
        usage_page: 0x000c,
        usage: 0x0001,
        family: Family::RazerMouse(&razer::BASILISK_V3),
        tier: Tier::Verified,
    },
    Descriptor {
        model: "asus-rog-strix-scope-ii-nx",
        name: "ASUS ROG Strix Scope II NX",
        vendor: "ASUS",
        kind: Kind::Keyboard,
        vid: 0x0b05,
        pid: 0x1ab3,
        interface: 1,
        usage_page: 0xff00,
        usage: 0x0001,
        family: Family::AsusKeyboard(&asus_keyboard::SCOPE_II_NX),
        tier: Tier::Verified,
    },
    Descriptor {
        model: "asus-aura-usb-19af",
        name: "ASUS Aura LED Controller",
        vendor: "ASUS",
        kind: Kind::Motherboard,
        vid: 0x0b05,
        pid: 0x19af,
        interface: 2,
        usage_page: 0xff72,
        usage: 0x00a1,
        family: Family::AsusAura(&asus_aura::STRIX_B850_F),
        tier: Tier::Verified,
    },
];

/// Exact selector match. Input collections (keyboard, mouse, consumer keys of other
/// interfaces) never match because interface, page and usage must all agree.
#[cfg(test)]
pub(crate) fn descriptor(
    vid: u16,
    pid: u16,
    interface: i32,
    usage_page: u16,
    usage: u16,
) -> Option<&'static Descriptor> {
    DESCRIPTORS.iter().find(|d| {
        (d.vid, d.pid, d.interface, d.usage_page, d.usage)
            == (vid, pid, interface, usage_page, usage)
    })
}

// ---------------------------------------------------------------------------------
// Instance keys

/// `<model>#<4 hex>`; the suffix is a 16-bit fold of FNV-1a over the normalised
/// interface path, so it is stable across reopen and differs between two identical
/// devices (different parent instance ids).
pub(crate) fn instance_key(model: &str, path: &str) -> String {
    let hash = fnv1a(normalize_path(path).as_bytes());
    format!("{model}#{:04x}", (hash >> 16) ^ (hash & 0xffff))
}

/// Lowercases a HID interface path and removes the parts that are specific to one
/// top-level collection: `&colNN` in the hardware id, the trailing collection index of
/// the instance id and the interface class GUID.
/// `\\?\hid#vid_046d&pid_0a78&mi_02&col03#9&23891d91&0&0002#{guid}` becomes
/// `\\?\hid#vid_046d&pid_0a78&mi_02#9&23891d91&0`.
pub(crate) fn normalize_path(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    let segments: Vec<&str> = lower.split('#').collect();
    if segments.len() < 3 {
        return lower;
    }
    let hardware: Vec<&str> = segments[1]
        .split('&')
        .filter(|token| !is_collection_token(token))
        .collect();
    let instance = segments[2]
        .rsplit_once('&')
        .map_or(segments[2], |(head, _)| head);
    format!("{}#{}#{}", segments[0], hardware.join("&"), instance)
}

fn is_collection_token(token: &str) -> bool {
    token.len() > 3 && token.starts_with("col") && token[3..].bytes().all(|b| b.is_ascii_hexdigit())
}

fn fnv1a(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |hash, &byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    })
}

// ---------------------------------------------------------------------------------
// Protocol seam and the generic device

/// One protocol family instance (ADR-005). Only sees [`Io`].
pub(crate) trait Protocol: Send {
    /// Read-only positive identification; learns topology. Returns a short,
    /// path-free summary for diagnostics.
    fn probe(&mut self, io: &mut dyn Io) -> Result<String, Fault>;
    /// Dry run: adopt the model's default topology without any I/O.
    fn assume(&mut self) -> String;
    /// Parts in inventory order.
    fn parts(&self) -> Vec<PartInfo>;
    /// Applies layout-affecting settings (strip lengths).
    fn configure(&mut self, _settings: &DeviceSettings) {}
    /// Enters volatile direct mode.
    fn init(&mut self, io: &mut dyn Io) -> Result<(), Fault>;
    /// Sends a frame given in inventory order; maps it to wire order itself.
    fn write(&mut self, io: &mut dyn Io, frame: &[Rgb]) -> Result<(), Fault>;
    fn min_interval(&self) -> Duration;
    /// Hand-back to firmware lighting, only where a known volatile sequence exists.
    fn release(&mut self, _io: &mut dyn Io) {}
    /// Firmware identification learned by the probe, if any.
    fn firmware(&self) -> Option<String> {
        None
    }
}

/// Who a device is, as shown in the inventory.
pub(crate) struct Identity {
    model: String,
    name: String,
    vendor: String,
    kind: Kind,
    experimental: bool,
    detail: String,
}

/// An opened device: identity + transport + protocol.
pub(crate) struct Lighting {
    identity: Identity,
    key: String,
    io: Box<dyn Io>,
    protocol: Box<dyn Protocol>,
    parts: Vec<PartInfo>,
    /// Probe result, for diagnostics (printed by the live probe test).
    #[cfg_attr(not(test), allow(dead_code))]
    summary: String,
}

impl Lighting {
    fn new(
        descriptor: &'static Descriptor,
        key: String,
        io: Box<dyn Io>,
        protocol: Box<dyn Protocol>,
        summary: String,
    ) -> Self {
        let mut detail = if descriptor.interface == ANY_INTERFACE {
            format!("USB HID {:04X}:{:04X}", descriptor.vid, descriptor.pid)
        } else {
            format!(
                "USB HID {:04X}:{:04X} · interface {}",
                descriptor.vid, descriptor.pid, descriptor.interface
            )
        };
        if let Some(firmware) = protocol.firmware() {
            detail.push_str(" · firmware ");
            detail.push_str(&firmware);
        }
        let identity = Identity {
            model: descriptor.model.to_owned(),
            name: descriptor.name.to_owned(),
            vendor: descriptor.vendor.to_owned(),
            kind: descriptor.kind,
            experimental: descriptor.tier == Tier::Experimental,
            detail,
        };
        Self::with_identity(identity, key, io, protocol, summary)
    }

    fn with_identity(
        identity: Identity,
        key: String,
        io: Box<dyn Io>,
        protocol: Box<dyn Protocol>,
        summary: String,
    ) -> Self {
        let parts = protocol.parts();
        Self {
            identity,
            key,
            io,
            protocol,
            parts,
            summary,
        }
    }

    fn led_count(&self) -> usize {
        self.parts.iter().map(|part| part.points.len()).sum()
    }
}

impl Device for Lighting {
    fn info(&self) -> DeviceInfo {
        DeviceInfo {
            experimental: self.identity.experimental,
            key: self.key.clone(),
            model: self.identity.model.clone(),
            name: self.identity.name.clone(),
            vendor: self.identity.vendor.clone(),
            kind: self.identity.kind,
            detail: self.identity.detail.clone(),
            parts: self.parts.clone(),
        }
    }

    fn configure(&mut self, settings: &DeviceSettings) -> bool {
        self.protocol.configure(settings);
        let parts = self.protocol.parts();
        if parts == self.parts {
            return false;
        }
        self.parts = parts;
        true
    }

    fn init(&mut self) -> Result<(), Fault> {
        self.protocol.init(self.io.as_mut())
    }

    fn write(&mut self, frame: &[Rgb]) -> Result<(), Fault> {
        let expected = self.led_count();
        if frame.len() != expected {
            return Err(Fault::Io(format!(
                "frame has {} colours, layout has {expected}",
                frame.len()
            )));
        }
        self.protocol.write(self.io.as_mut(), frame)
    }

    fn min_interval(&self) -> Duration {
        self.protocol.min_interval()
    }

    fn release(&mut self) {
        self.protocol.release(self.io.as_mut());
    }
}

// ---------------------------------------------------------------------------------
// Shared layout helpers

/// Static description of one part of a model.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PartSpec {
    pub key: &'static str,
    pub name: &'static str,
    pub kind: Kind,
    /// Default centre on the desk canvas (fractions).
    pub home: [f32; 2],
    pub extent: [f32; 2],
    pub spread: [f32; 2],
    /// LED positions in part-local coordinates, inventory order.
    pub points: &'static [[f32; 2]],
}

impl PartSpec {
    pub fn info(&self) -> PartInfo {
        PartInfo {
            key: self.key.to_owned(),
            name: self.name.to_owned(),
            kind: self.kind,
            extent: self.extent,
            home: home(self.home),
            spread: self.spread,
            points: self.points.to_vec(),
            adjustable: false,
        }
    }
}

pub(crate) fn home([x, y]: [f32; 2]) -> Placement {
    Placement {
        x,
        y,
        scale: 1.0,
        rotation: 0.0,
    }
}

/// Centres of cells on a `columns` x `rows` grid, from `(column, row)` pairs.
pub(crate) const fn grid_points<const N: usize>(
    cells: &[(u8, u8); N],
    columns: f32,
    rows: f32,
) -> [[f32; 2]; N] {
    let mut out = [[0.0; 2]; N];
    let mut i = 0;
    while i < N {
        out[i] = [
            (cells[i].0 as f32 + 0.5) / columns,
            (cells[i].1 as f32 + 0.5) / rows,
        ];
        i += 1;
    }
    out
}

/// LEDs evenly spaced along the vertical centre line of a part.
pub(crate) fn vertical_points(count: usize) -> Vec<[f32; 2]> {
    (0..count)
        .map(|i| [0.5, (i as f32 + 0.5) / count as f32])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dry(descriptor: &'static Descriptor) -> Lighting {
        let mut protocol = descriptor.family.build();
        let summary = protocol.assume();
        Lighting::new(
            descriptor,
            format!("{}#0000", descriptor.model),
            Box::new(MockIo::new()),
            protocol,
            summary,
        )
    }

    fn by_model(model: &str) -> &'static Descriptor {
        DESCRIPTORS.iter().find(|d| d.model == model).unwrap()
    }

    #[test]
    fn selectors_exclude_input_collections_and_other_models() {
        assert_eq!(
            descriptor(0x046d, 0x0a78, 2, 0xff43, 0x0202).unwrap().model,
            "logitech-g560"
        );
        assert_eq!(
            descriptor(0x1532, 0x0099, 3, 0x000c, 0x0001).unwrap().model,
            "razer-basilisk-v3"
        );
        assert_eq!(
            descriptor(0x0b05, 0x1ab3, 1, 0xff00, 0x0001).unwrap().model,
            "asus-rog-strix-scope-ii-nx"
        );
        assert_eq!(
            descriptor(0x0b05, 0x19af, 2, 0xff72, 0x00a1).unwrap().model,
            "asus-aura-usb-19af"
        );
        // G560 consumer-control and telephony collections on the same interface.
        assert!(descriptor(0x046d, 0x0a78, 2, 0x000c, 0x0001).is_none());
        assert!(descriptor(0x046d, 0x0a78, 2, 0x000b, 0x0005).is_none());
        // Basilisk mouse and keyboard collections.
        assert!(descriptor(0x1532, 0x0099, 0, 0x0001, 0x0002).is_none());
        assert!(descriptor(0x1532, 0x0099, 1, 0x0001, 0x0006).is_none());
        // Consumer control of the Basilisk on another interface.
        assert!(descriptor(0x1532, 0x0099, 1, 0x000c, 0x0001).is_none());
        // Scope keyboard input and the vendor collection of interface 2.
        assert!(descriptor(0x0b05, 0x1ab3, 0, 0x0001, 0x0006).is_none());
        assert!(descriptor(0x0b05, 0x1ab3, 2, 0xff00, 0x0001).is_none());
        // Other PIDs, including the absent ROG monitor.
        assert!(descriptor(0x0b05, 0x1ab4, 1, 0xff00, 0x0001).is_none());
        assert!(descriptor(0x0b05, 0x1cbc, 1, 0xff72, 0x00a1).is_none());
        assert!(descriptor(0x046d, 0x0a79, 2, 0xff43, 0x0202).is_none());
    }

    #[test]
    fn descriptor_rows_are_unique() {
        for (i, a) in DESCRIPTORS.iter().enumerate() {
            for b in &DESCRIPTORS[i + 1..] {
                assert_ne!(a.model, b.model);
                assert_ne!(
                    (a.vid, a.pid, a.interface, a.usage_page, a.usage),
                    (b.vid, b.pid, b.interface, b.usage_page, b.usage)
                );
            }
        }
    }

    #[test]
    fn keys_are_stable_across_collections_and_distinct_between_devices() {
        let g560_col3 = r"\\?\HID#VID_046D&PID_0A78&MI_02&COL03#9&23891D91&0&0002#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let g560_col1 = r"\\?\hid#vid_046d&pid_0a78&mi_02&col01#9&23891d91&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        let other = r"\\?\hid#vid_046d&pid_0a78&mi_02&col03#9&7777aaaa&0&0002#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert_eq!(
            normalize_path(g560_col3),
            r"\\?\hid#vid_046d&pid_0a78&mi_02#9&23891d91&0"
        );
        let key = instance_key("logitech-g560", g560_col3);
        assert_eq!(key, instance_key("logitech-g560", g560_col1));
        assert_ne!(key, instance_key("logitech-g560", other));
        assert!(key.starts_with("logitech-g560#"));
        assert_eq!(key.len(), "logitech-g560#".len() + 4);
        // Nested collections (Basilisk interface 0) lose every &colNN token.
        assert_eq!(
            normalize_path(r"\\?\hid#vid_1532&pid_0099&mi_00&col03&col01#b&14698b24&0&0000#{x}"),
            r"\\?\hid#vid_1532&pid_0099&mi_00#b&14698b24&0"
        );
        // Unknown shapes still hash deterministically.
        assert_eq!(instance_key("m", "abc"), instance_key("m", "ABC"));
        // FNV-1a reference value.
        assert_eq!(fnv1a(b"a"), 0xe40c_292c);
    }

    #[test]
    fn layouts_keep_points_inside_parts_and_parts_on_canvas() {
        for descriptor in &DESCRIPTORS {
            for lengths in [0u16, 1, 120, 300] {
                let mut device = dry(descriptor);
                let mut settings = DeviceSettings::default();
                for part in device.info().parts.iter().filter(|p| p.adjustable) {
                    settings.strip_lengths.insert(part.key.clone(), lengths);
                }
                device.configure(&settings);
                let info = device.info();
                assert_eq!(info.kind, descriptor.kind);
                assert!(!info.detail.contains('\\') && !info.detail.contains('#'));
                let mut keys: Vec<&str> = info.parts.iter().map(|p| p.key.as_str()).collect();
                keys.sort_unstable();
                keys.dedup();
                assert_eq!(keys.len(), info.parts.len(), "{}", descriptor.model);
                for part in &info.parts {
                    assert!(!part.name.is_empty());
                    assert!(
                        part.points
                            .iter()
                            .flatten()
                            .all(|v| (0.0..=1.0).contains(v))
                    );
                    let home = part.home;
                    assert!((0.0..=1.0).contains(&home.x) && (0.0..=1.0).contains(&home.y));
                    assert!(part.extent.iter().all(|v| *v > 0.0 && *v <= 1.0));
                    assert!(part.spread.iter().all(|v| *v > 0.0 && *v < 0.5));
                    if part.adjustable {
                        assert_eq!(part.points.len(), usize::from(lengths.min(120)));
                    }
                }
                // A frame of exactly led_count colours is accepted.
                let frame = vec![[1, 2, 3]; info.led_count()];
                device.write(&frame).unwrap();
                assert!(device.write(&frame[1..]).is_err(), "wrong length refused");
            }
        }
    }

    #[test]
    fn configure_reports_only_layout_changes() {
        let mut aura = dry(by_model("asus-aura-usb-19af"));
        let before = aura.info().led_count();
        let mut settings = DeviceSettings::default();
        assert!(!aura.configure(&settings), "defaults change nothing");
        settings.brightness = 0.3;
        settings.color_override = Some([1, 2, 3]);
        assert!(!aura.configure(&settings), "non-layout settings");
        settings.strip_lengths.insert("argb1".into(), 30);
        assert!(aura.configure(&settings));
        let unset = usize::from(asus_aura::DEFAULT_STRIP);
        assert_eq!(aura.info().led_count(), before - unset + 30);
        assert!(!aura.configure(&settings), "same lengths again");
        settings.strip_lengths.insert("argb1".into(), 500);
        assert!(aura.configure(&settings));
        assert_eq!(
            aura.info().led_count(),
            before - unset + 120,
            "clamped at 120"
        );
        settings.strip_lengths.insert("argb1".into(), 200);
        assert!(!aura.configure(&settings), "still clamped at 120");
        settings.strip_lengths.insert("unknown".into(), 5);
        assert!(!aura.configure(&settings), "unknown parts are ignored");

        let mut mouse = dry(by_model("razer-basilisk-v3"));
        settings.strip_lengths.insert("mouse".into(), 4);
        assert!(!mouse.configure(&settings), "fixed layouts never change");
    }

    #[test]
    fn dry_run_info_is_complete() {
        let expect = [
            ("logitech-g560", 4, vec!["left", "right"]),
            ("razer-basilisk-v3", 11, vec!["mouse"]),
            ("asus-rog-strix-scope-ii-nx", 109, vec!["keys"]),
            (
                "asus-aura-usb-19af",
                // Onboard LEDs plus three headers at the unset default.
                2 + 3 * usize::from(asus_aura::DEFAULT_STRIP),
                vec!["onboard", "argb1", "argb2", "argb3"],
            ),
        ];
        for (model, leds, parts) in expect {
            let info = dry(by_model(model)).info();
            assert_eq!(info.led_count(), leds, "{model}");
            let keys: Vec<&str> = info.parts.iter().map(|p| p.key.as_str()).collect();
            assert_eq!(keys, parts, "{model}");
        }
        let detail = dry(by_model("razer-basilisk-v3")).info().detail;
        assert_eq!(detail, "USB HID 1532:0099 · interface 3");
    }

    /// The studio paints `DeviceInfo::led_index(part, point)` on the inventory the engine
    /// publishes; the runtime renders that index onto the same LED of the frame it writes.
    #[test]
    fn painted_led_index_lands_on_the_same_led_in_the_written_frame() {
        use chroma_core::{Effect, Frame, Scene};
        let mut aura = dry(by_model("asus-aura-usb-19af"));
        let mut settings = DeviceSettings::default();
        settings.strip_lengths.insert("argb1".into(), 5);
        aura.configure(&settings);
        let info = aura.info();
        assert!(info.parts.len() > 2, "multi-part device");
        let argb2 = info.parts.iter().position(|p| p.key == "argb2").unwrap();
        let offset: usize = info.parts[..argb2].iter().map(|p| p.points.len()).sum();
        let index = info.led_index(argb2, 2).unwrap();
        assert_eq!(index as usize, offset + 2);
        assert_eq!(info.led_position(index), Some((argb2, 2)));

        settings.led_colors.insert(index, [250, 10, 20]);
        settings.led_colors.insert(0, [1, 200, 3]);
        assert!(
            !aura.configure(&settings),
            "painting never changes the layout"
        );
        let mut scene = Scene {
            effect: Effect::Solid,
            color: [9, 9, 9],
            brightness: 1.0,
            ..Scene::default()
        };
        scene.devices.insert(info.key.clone(), settings);
        let info = aura.info();
        let mut frame = Vec::new();
        scene.render(&info, &scene.program(), &Frame::at(0.0, 0), &mut frame);
        assert_eq!(frame.len(), info.led_count());
        assert_eq!(frame[index as usize], [250, 10, 20]);
        assert_eq!(frame[0], [1, 200, 3]);
        let plain = frame.iter().filter(|c| **c == [9, 9, 9]).count();
        assert_eq!(plain, info.led_count() - 2, "only the painted LEDs differ");
        aura.write(&frame).unwrap();
    }

    fn node(vid: u16, pid: u16, interface: i32, page: u16, usage: u16, path: &str) -> Node {
        Node {
            vid,
            pid,
            interface,
            usage_page: page,
            usage,
            path: CString::new(path).unwrap(),
            product: String::new(),
            vendor: String::new(),
        }
    }

    const G560_VHF: &str =
        r"\\?\HID#HID_DEVICE_SYSTEM_VHF#9&30D5D8A9&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";

    fn picked(selected: &[(Pick, Node)]) -> Vec<String> {
        selected
            .iter()
            .map(|(pick, node)| match pick {
                Pick::Native(d) => format!("native {}", d.model),
                Pick::LampArray => format!("lamparray {:04x}:{:04x}", node.vid, node.pid),
                Pick::HandledNatively(d) => format!("handled {}", d.model),
                Pick::OtherLighting => format!("other {:04x}", node.usage),
            })
            .collect()
    }

    #[test]
    fn a_native_row_device_is_not_offered_twice() {
        let nodes = vec![
            // G560 lighting collection and its Windows LampArray (VHF) node.
            node(
                0x046d,
                0x0a78,
                2,
                0xff43,
                0x0202,
                r"\\?\hid#vid_046d&pid_0a78&mi_02&col03#9&1&0&0002#{x}",
            ),
            node(0x046d, 0x0a78, -1, 0x0059, 0x0001, G560_VHF),
            // A keyboard nobody has a row for, with a second page-0x59 collection.
            node(
                0x1234,
                0x5678,
                0,
                0x0059,
                0x0001,
                r"\\?\hid#vid_1234&pid_5678&mi_00&col02#7&2&0&0001#{x}",
            ),
            node(
                0x1234,
                0x5678,
                0,
                0x0059,
                0x0002,
                r"\\?\hid#vid_1234&pid_5678&mi_00&col03#7&2&0&0002#{x}",
            ),
            // Plain input collections.
            node(
                0x1234,
                0x5678,
                0,
                0x0001,
                0x0006,
                r"\\?\hid#vid_1234&pid_5678&mi_00&col01#7&2&0&0000#{x}",
            ),
            node(
                0x1532,
                0x0099,
                0,
                0x0001,
                0x0002,
                r"\\?\hid#vid_1532&pid_0099&mi_00#b&1&0&0000#{x}",
            ),
        ];
        let selected = select(&DESCRIPTORS, nodes, ScanOptions::default());
        assert_eq!(
            picked(&selected),
            vec![
                "native logitech-g560",
                "handled logitech-g560",
                "lamparray 1234:5678",
                "other 0002",
            ]
        );
        assert_eq!(
            describe(selected[1].0, &selected[1].1),
            "handled by the native driver (Logitech G560)"
        );
        let line = describe(selected[2].0, &selected[2].1);
        assert!(
            line.starts_with("LampArray candidate lamparray-1234-5678#"),
            "{line}"
        );
        assert_eq!(
            line.len(),
            "LampArray candidate lamparray-1234-5678#".len() + 4
        );
        // Same key scheme as every other device.
        assert_eq!(
            instance_key("lamparray-046d-0a78", G560_VHF),
            instance_key("lamparray-046d-0a78", &G560_VHF.to_lowercase())
        );
    }

    static TIERED: [Descriptor; 2] = [
        Descriptor {
            model: "verified-mouse",
            name: "Verified mouse",
            vendor: "Test",
            kind: Kind::Mouse,
            vid: 0x1532,
            pid: 0x0099,
            interface: 3,
            usage_page: 0x000c,
            usage: 0x0001,
            family: Family::RazerMouse(&razer::BASILISK_V3),
            tier: Tier::Verified,
        },
        Descriptor {
            model: "experimental-mouse",
            name: "Experimental mouse",
            vendor: "Test",
            kind: Kind::Mouse,
            vid: 0x1532,
            pid: 0x00aa,
            interface: 3,
            usage_page: 0x000c,
            usage: 0x0001,
            family: Family::RazerMouse(&razer::BASILISK_V3),
            tier: Tier::Experimental,
        },
    ];

    #[test]
    fn experimental_rows_are_hidden_with_the_switch_off() {
        let nodes = || {
            vec![
                node(0x1532, 0x0099, 3, 0x000c, 0x0001, "a"),
                node(0x1532, 0x00aa, 3, 0x000c, 0x0001, "b"),
                // The experimental device's LampArray node.
                node(0x1532, 0x00aa, 4, 0x0059, 0x0001, "c"),
            ]
        };
        let off = select(
            &TIERED,
            nodes(),
            ScanOptions {
                experimental: false,
            },
        );
        assert_eq!(
            picked(&off),
            vec!["native verified-mouse", "lamparray 1532:00aa"],
            "off: the experimental row is not active, the standard driver may take it"
        );
        let on = select(&TIERED, nodes(), ScanOptions { experimental: true });
        assert_eq!(
            picked(&on),
            vec![
                "native verified-mouse",
                "native experimental-mouse",
                "handled experimental-mouse",
            ]
        );
        assert!(DESCRIPTORS.iter().all(|d| d.tier == Tier::Verified));
        // The tier reaches the inventory.
        let mut protocol = TIERED[1].family.build();
        let summary = protocol.assume();
        let device = Lighting::new(
            &TIERED[1],
            "k#0000".into(),
            Box::new(MockIo::new()),
            protocol,
            summary,
        );
        assert!(device.info().experimental);
        assert!(!dry(&TIERED[0]).info().experimental);
    }

    #[test]
    fn lamparray_devices_get_their_identity_from_the_device() {
        let mut protocol = lamparray::LampArray::new();
        let summary = protocol.assume();
        let identity = Identity {
            model: lamparray_model(0x046d, 0x0a78),
            name: "G560 Gaming Speaker".into(),
            vendor: "Logitech".into(),
            kind: protocol.kind(),
            experimental: false,
            detail: format!("HID LampArray 046D:0A78 · {} lamps", protocol.lamp_count()),
        };
        let mut device = Lighting::with_identity(
            identity,
            "lamparray-046d-0a78#0000".into(),
            Box::new(MockIo::new()),
            Box::new(protocol),
            summary,
        );
        let info = device.info();
        assert_eq!(info.model, "lamparray-046d-0a78");
        assert_eq!(info.name, "G560 Gaming Speaker");
        assert_eq!(info.kind, Kind::Generic);
        assert_eq!(info.led_count(), 8);
        assert!(!info.experimental);
        assert!(!info.detail.contains('\\') && !info.detail.contains('#'));
        device.init().unwrap();
        device.write(&[[9, 9, 9]; 8]).unwrap();
        assert!(device.write(&[[9, 9, 9]; 7]).is_err());
        assert_eq!(device.min_interval(), Duration::from_millis(16));
    }

    /// Fan bring-up: holds a fixed pattern on the Aura board through the real driver
    /// (volatile direct mode only): ARGB header 1 red, 2 green, 3 blue (120 LEDs each),
    /// onboard and 12 V headers white. Stop the engine first.
    /// `OC_FAN_TEST_SECS=180 cargo test -p chroma-engine --release -- --ignored live_fan_pattern --nocapture`.
    #[test]
    #[ignore = "needs the attached hardware"]
    fn live_fan_pattern() {
        let secs: u64 = std::env::var("OC_FAN_TEST_SECS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(30);
        let candidates = scan(IoMode::Hardware, ScanOptions::default()).expect("scan");
        let aura = candidates
            .iter()
            .find(|c| c.key.starts_with("asus-aura-usb"))
            .expect("Aura controller");
        let mut device = aura.open(IoMode::Hardware).expect("open");
        let mut settings = DeviceSettings::default();
        for c in 1..=3 {
            settings.strip_lengths.insert(format!("argb{c}"), 120);
        }
        device.configure(&settings);
        let info = device.info();
        let mut frame = Vec::new();
        for part in &info.parts {
            let color = match part.key.as_str() {
                "argb1" => [255, 0, 0],
                "argb2" => [0, 255, 0],
                "argb3" => [0, 0, 255],
                _ => [255, 255, 255],
            };
            println!("{:<8} {:>3} LEDs {:?}", part.key, part.points.len(), color);
            frame.extend(std::iter::repeat_n(color, part.points.len()));
        }
        device.init().expect("init");
        let end = std::time::Instant::now() + Duration::from_secs(secs);
        let mut frames = 0u32;
        while std::time::Instant::now() < end {
            device.write(&frame).expect("write");
            frames += 1;
            std::thread::sleep(Duration::from_millis(50));
        }
        println!("{frames} frames written without error");
    }

    /// Which fans hang on which ARGB header: lights header 1, 2, 3 in turn in white
    /// (same in every colour order), everything else dark, 5 s each, four rounds.
    /// `cargo test -p chroma-engine --release -- --ignored live_header_ident --nocapture`
    #[test]
    #[ignore = "needs the attached hardware"]
    fn live_header_ident() {
        let candidates = scan(IoMode::Hardware, ScanOptions::default()).expect("scan");
        let aura = candidates
            .iter()
            .find(|c| c.key.starts_with("asus-aura-usb"))
            .expect("Aura controller");
        let mut device = aura.open(IoMode::Hardware).expect("open");
        let mut settings = DeviceSettings::default();
        for c in 1..=3 {
            settings.strip_lengths.insert(format!("argb{c}"), 120);
        }
        device.configure(&settings);
        let info = device.info();
        device.init().expect("init");
        for round in 0..4 {
            for lit in 1..=3 {
                println!("round {} header {lit}", round + 1);
                let mut frame = Vec::new();
                for part in &info.parts {
                    let on = part.key == format!("argb{lit}");
                    let color = if on { [255, 255, 255] } else { [0, 0, 0] };
                    frame.extend(std::iter::repeat_n(color, part.points.len()));
                }
                let end = std::time::Instant::now() + Duration::from_secs(5);
                while std::time::Instant::now() < end {
                    device.write(&frame).expect("write");
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    /// Which lights hang on the mainboard channel's slots (onboard LEDs, then the 12 V
    /// header slots): lights one slot at a time in white, 6 s each, three rounds.
    /// `cargo test -p chroma-engine --release -- --ignored live_slot_ident --nocapture`
    #[test]
    #[ignore = "needs the attached hardware"]
    fn live_slot_ident() {
        let candidates = scan(IoMode::Hardware, ScanOptions::default()).expect("scan");
        let aura = candidates
            .iter()
            .find(|c| c.key.starts_with("asus-aura-usb"))
            .expect("Aura controller");
        let mut device = aura.open(IoMode::Hardware).expect("open");
        device.configure(&DeviceSettings::default());
        let info = device.info();
        let slots: Vec<String> = info
            .parts
            .iter()
            .filter(|p| !p.key.starts_with("argb"))
            .flat_map(|p| (0..p.points.len()).map(move |i| format!("{} #{}", p.key, i + 1)))
            .collect();
        let total = info.led_count();
        device.init().expect("init");
        for round in 0..3 {
            for (slot, name) in slots.iter().enumerate() {
                println!("round {} slot {} ({name})", round + 1, slot + 1);
                let mut frame = vec![[0, 0, 0]; total];
                frame[slot] = [255, 255, 255];
                let end = std::time::Instant::now() + Duration::from_secs(6);
                while std::time::Instant::now() < end {
                    device.write(&frame).expect("write");
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
        }
    }

    #[test]
    fn memory_is_asked_again_only_where_the_bus_was_busy() {
        use ene_dram::fake::FakeEne;
        let stick = FakeEne::new(0x73, "AUDA0-E6K5-0101", 8);
        let mut map = MemoryMap::new();
        let mut now = Instant::now();
        stick.fail(Some(Fault::Busy));
        map.look(&stick, now);
        assert_eq!(map.unsure.len(), 8, "nothing could be asked");
        assert_eq!(map.sticks().count(), 0);
        stick.fail(None);
        map.look(&stick, now + Duration::from_secs(1));
        assert_eq!(map.unsure.len(), 8, "too soon to look again");
        now += MemoryMap::PAUSE;
        map.look(&stick, now);
        assert!(map.unsure.is_empty());
        assert_eq!(map.sticks().collect::<Vec<_>>(), [(1, 0x73)]);
        // Settled answers stay, whatever the bus does later.
        stick.fail(Some(Fault::Busy));
        map.look(&stick, now + MemoryMap::PAUSE);
        assert_eq!(map.sticks().count(), 1);

        // A stick above an unanswered address waits, so its number never changes.
        let map = MemoryMap {
            found: vec![0x71, 0x74],
            unsure: vec![(0x73, 0), (0x75, 0)],
            looked: None,
        };
        assert_eq!(map.sticks().collect::<Vec<_>>(), [(1, 0x71)]);
    }

    #[test]
    fn an_address_that_only_times_out_is_given_up_after_a_few_looks() {
        let stick = ene_dram::fake::FakeEne::new(0x73, "AUDA0-E6K5-0101", 8);
        stick.fail(Some(Fault::Timeout));
        let mut map = MemoryMap::new();
        let mut now = Instant::now();
        for _ in 1..MemoryMap::LOOKS {
            map.look(&stick, now);
            assert_eq!(map.unsure.len(), 8);
            now += MemoryMap::PAUSE;
        }
        map.look(&stick, now);
        assert!(map.unsure.is_empty() && map.found.is_empty());
        // A device change or resume asks once more, at once.
        stick.fail(None);
        map.start_over();
        map.look(&stick, now);
        assert_eq!(map.sticks().collect::<Vec<_>>(), [(1, 0x73)]);
        // The stick in use stays listed while the addresses above it are asked again.
        map.start_over();
        assert_eq!((map.unsure.len(), map.found.len()), (4, 1));
        assert_eq!(map.sticks().count(), 1);
    }

    /// Read-only bring-up check against the attached hardware:
    /// `cargo test -p chroma-engine -- --ignored live_probe --nocapture`.
    /// Opens each candidate and runs its probe (queries only); never calls `init`
    /// or `write`.
    #[test]
    #[ignore = "needs the attached hardware"]
    fn live_probe() {
        let candidates = scan(IoMode::Hardware, ScanOptions::default()).expect("scan");
        println!("scan: {} candidate(s)", candidates.len());
        for candidate in &candidates {
            println!("- {} ({})", candidate.key, candidate.name);
            match candidate.connect(IoMode::Hardware) {
                Ok(device) => {
                    let info = device.info();
                    println!("  detail: {}", info.detail);
                    println!("  leds:   {}", info.led_count());
                    for part in &info.parts {
                        println!(
                            "  part {:<8} {:<22} {:>3} led(s){}",
                            part.key,
                            part.name,
                            part.points.len(),
                            if part.adjustable { " adjustable" } else { "" }
                        );
                    }
                    println!("  min interval: {:?}", device.min_interval());
                    println!("  probe: {}", device.summary);
                }
                Err(fault) => println!("  probe fault: {fault:?} ({fault})"),
            }
        }
    }
}
