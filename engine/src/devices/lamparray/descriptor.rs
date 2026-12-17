//! HID report-descriptor parser for the LampArray collection (usage page 0x59, ADR-023).
//! Notes: docs/protocols/hid-lamparray.md.
//!
//! Handles short items (long items are skipped), the global state with push and pop,
//! report ids, report size and count, usage pages, usages (16-bit and 32-bit extended),
//! usage ranges and logical minimum and maximum. The result is a [`FieldMap`]: for each
//! of the six LampArray reports its id, type, length and, per usage, every bit offset
//! the usage occupies.

use std::collections::{BTreeMap, BTreeSet};

/// Lighting and Illumination usage page.
pub const PAGE: u16 = 0x59;

/// Usage ids of the Lighting and Illumination page used by the driver.
pub mod usage {
    pub const LAMP_ARRAY: u16 = 0x01;
    pub const ATTRIBUTES_REPORT: u16 = 0x02;
    pub const LAMP_COUNT: u16 = 0x03;
    pub const BOX_WIDTH: u16 = 0x04;
    pub const BOX_HEIGHT: u16 = 0x05;
    pub const BOX_DEPTH: u16 = 0x06;
    pub const KIND: u16 = 0x07;
    pub const MIN_UPDATE_INTERVAL: u16 = 0x08;
    pub const REQUEST_REPORT: u16 = 0x20;
    pub const LAMP_ID: u16 = 0x21;
    pub const RESPONSE_REPORT: u16 = 0x22;
    pub const POSITION_X: u16 = 0x23;
    pub const POSITION_Y: u16 = 0x24;
    pub const POSITION_Z: u16 = 0x25;
    pub const PURPOSES: u16 = 0x26;
    #[allow(dead_code)] // parsed and listed, not used by the driver
    pub const UPDATE_LATENCY: u16 = 0x27;
    pub const RED_LEVELS: u16 = 0x28;
    pub const GREEN_LEVELS: u16 = 0x29;
    pub const BLUE_LEVELS: u16 = 0x2a;
    pub const INTENSITY_LEVELS: u16 = 0x2b;
    pub const PROGRAMMABLE: u16 = 0x2c;
    #[allow(dead_code)] // parsed and listed, not used by the driver
    pub const INPUT_BINDING: u16 = 0x2d;
    pub const MULTI_UPDATE_REPORT: u16 = 0x50;
    pub const RED: u16 = 0x51;
    pub const GREEN: u16 = 0x52;
    pub const BLUE: u16 = 0x53;
    pub const INTENSITY: u16 = 0x54;
    pub const UPDATE_FLAGS: u16 = 0x55;
    pub const RANGE_UPDATE_REPORT: u16 = 0x60;
    pub const LAMP_ID_START: u16 = 0x61;
    pub const LAMP_ID_END: u16 = 0x62;
    pub const CONTROL_REPORT: u16 = 0x70;
    pub const AUTONOMOUS_MODE: u16 = 0x71;
}

use usage::*;

/// The six report collections, in descriptor order of the reference.
const ROLES: [u16; 6] = [
    ATTRIBUTES_REPORT,
    REQUEST_REPORT,
    RESPONSE_REPORT,
    MULTI_UPDATE_REPORT,
    RANGE_UPDATE_REPORT,
    CONTROL_REPORT,
];

/// Usages a device must declare, per report. The response report only needs its LampId:
/// missing attributes there get defaults (position 0, full levels, programmable).
/// Intensity (0x54) is optional in both update reports.
const REQUIRED: [(u16, &[u16]); 6] = [
    (
        ATTRIBUTES_REPORT,
        &[
            LAMP_COUNT,
            BOX_WIDTH,
            BOX_HEIGHT,
            BOX_DEPTH,
            KIND,
            MIN_UPDATE_INTERVAL,
        ],
    ),
    (REQUEST_REPORT, &[LAMP_ID]),
    (RESPONSE_REPORT, &[LAMP_ID]),
    (
        MULTI_UPDATE_REPORT,
        &[LAMP_COUNT, UPDATE_FLAGS, LAMP_ID, RED, GREEN, BLUE],
    ),
    (
        RANGE_UPDATE_REPORT,
        &[UPDATE_FLAGS, LAMP_ID_START, LAMP_ID_END, RED, GREEN, BLUE],
    ),
    (CONTROL_REPORT, &[AUTONOMOUS_MODE]),
];

/// Largest report the parser accepts (bytes after the id).
const MAX_REPORT_BYTES: u32 = 8192;
/// Usage ranges longer than this are not expanded (array items of other pages).
const MAX_RANGE: u32 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReportKind {
    Input,
    Output,
    Feature,
}

/// One usage inside one report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    pub usage: u16,
    pub report_id: u8,
    pub kind: ReportKind,
    /// Bit offset of the first occurrence, counted from the first byte after the id.
    pub bit_offset: u32,
    pub bit_size: u32,
    /// Number of occurrences (array slots), equal to `offsets.len()`.
    pub count: usize,
    /// Bit offset of every occurrence, in descriptor order.
    pub offsets: Vec<u32>,
    pub logical_min: i64,
    pub logical_max: i64,
}

/// One LampArray report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// Collection usage (0x02, 0x20, 0x22, 0x50, 0x60 or 0x70).
    pub role: u16,
    pub id: u8,
    pub kind: ReportKind,
    /// Buffer length including the report-id byte.
    pub len: usize,
    pub fields: Vec<Field>,
}

impl Report {
    pub fn field(&self, usage: u16) -> Option<&Field> {
        self.fields.iter().find(|f| f.usage == usage)
    }
}

/// The parsed LampArray collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FieldMap {
    pub attributes: Report,
    pub request: Report,
    pub response: Report,
    pub multi: Report,
    pub range: Report,
    pub control: Report,
    /// Lamps per multi-update report: the LampId slots, limited by the channel slots and
    /// the LampCount field's logical maximum.
    pub batch: usize,
    /// Longest feature report of the collection including the id byte; Windows wants
    /// feature reads at least this long.
    pub feature_len: usize,
}

impl FieldMap {
    /// Whether the update reports carry an intensity channel.
    pub fn has_intensity(&self) -> bool {
        self.multi.field(INTENSITY).is_some() && self.range.field(INTENSITY).is_some()
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Globals {
    page: u16,
    logical_min: i64,
    /// Raw logical maximum and its item size, reinterpreted at the main item.
    logical_max: (u32, usize),
    report_size: u32,
    report_id: u8,
    report_count: u32,
}

impl Globals {
    /// Logical maximum, read as unsigned when the minimum is not negative and the signed
    /// reading would be below it (`25 FF` meaning 255, a common descriptor slip).
    fn logical_max(&self) -> i64 {
        let (raw, size) = self.logical_max;
        let signed = sign_extend(raw, size);
        if self.logical_min >= 0 && signed < self.logical_min {
            i64::from(raw)
        } else {
            signed
        }
    }
}

#[derive(Default)]
struct Locals {
    usages: Vec<(u16, u16)>,
    min: Option<(u16, u16)>,
    max: Option<(u16, u16)>,
}

impl Locals {
    fn expand_range(&mut self) {
        if let (Some((page, lo)), Some((_, hi))) = (self.min, self.max) {
            let span = u32::from(hi.saturating_sub(lo)).min(MAX_RANGE - 1);
            for i in 0..=span {
                self.usages.push((page, lo + i as u16));
            }
            self.min = None;
            self.max = None;
        }
    }
}

#[derive(Clone, Copy)]
struct Collection {
    kind: u32,
    usage: Option<(u16, u16)>,
}

struct RawField {
    kind: ReportKind,
    id: u8,
    usage: u16,
    offset: u32,
    size: u32,
    logical_min: i64,
    logical_max: i64,
    role: Option<u16>,
}

fn sign_extend(raw: u32, size: usize) -> i64 {
    match size {
        1 => i64::from(raw as u8 as i8),
        2 => i64::from(raw as u16 as i16),
        4 => i64::from(raw as i32),
        _ => 0,
    }
}

/// Parses a report descriptor and maps the LampArray collection's reports.
pub fn parse(bytes: &[u8]) -> Result<FieldMap, String> {
    let mut globals = Globals::default();
    let mut stack: Vec<Globals> = Vec::new();
    let mut locals = Locals::default();
    let mut collections: Vec<Collection> = Vec::new();
    // Bit cursor per (type, report id); report ids share one namespace per device.
    let mut cursors: BTreeMap<(ReportKind, u8), u32> = BTreeMap::new();
    // Reports seen inside the LampArray application collection.
    let mut lamp_reports: BTreeSet<(ReportKind, u8)> = BTreeSet::new();
    let mut fields: Vec<RawField> = Vec::new();
    let mut found_application = false;

    let mut i = 0;
    while i < bytes.len() {
        let prefix = bytes[i];
        if prefix == 0xfe {
            // Long item: size byte, tag byte, data.
            let size = usize::from(*bytes.get(i + 1).ok_or("truncated long item")?);
            i += 3 + size;
            continue;
        }
        let size = [0usize, 1, 2, 4][usize::from(prefix & 0x03)];
        let data = bytes
            .get(i + 1..i + 1 + size)
            .ok_or_else(|| format!("truncated item at byte {i}"))?;
        let raw = data
            .iter()
            .rev()
            .fold(0u32, |acc, &b| (acc << 8) | u32::from(b));
        let item_type = (prefix >> 2) & 0x03;
        let tag = prefix >> 4;
        i += 1 + size;

        match (item_type, tag) {
            // Main items.
            (0, 0x8 | 0x9 | 0xb) => {
                let kind = match tag {
                    0x8 => ReportKind::Input,
                    0x9 => ReportKind::Output,
                    _ => ReportKind::Feature,
                };
                locals.expand_range();
                let key = (kind, globals.report_id);
                let start = *cursors.get(&key).unwrap_or(&0);
                let span = globals
                    .report_size
                    .checked_mul(globals.report_count)
                    .and_then(|bits| bits.checked_add(start))
                    .filter(|&end| end <= MAX_REPORT_BYTES * 8)
                    .ok_or_else(|| format!("report {} is too long", globals.report_id))?;
                cursors.insert(key, span);
                let in_lamp_array = collections
                    .iter()
                    .any(|c| c.kind == 0x01 && c.usage == Some((PAGE, LAMP_ARRAY)));
                if in_lamp_array {
                    lamp_reports.insert(key);
                    let variable = raw & 0x02 != 0;
                    if variable && !locals.usages.is_empty() {
                        let role = collections
                            .iter()
                            .rev()
                            .filter_map(|c| c.usage)
                            .find(|&(page, id)| page == PAGE && ROLES.contains(&id))
                            .map(|(_, id)| id);
                        let logical_max = globals.logical_max();
                        for slot in 0..globals.report_count {
                            let index = (slot as usize).min(locals.usages.len() - 1);
                            let (page, id) = locals.usages[index];
                            if page != PAGE {
                                continue;
                            }
                            fields.push(RawField {
                                kind,
                                id: globals.report_id,
                                usage: id,
                                offset: start + slot * globals.report_size,
                                size: globals.report_size,
                                logical_min: globals.logical_min,
                                logical_max,
                                role,
                            });
                        }
                    }
                }
                locals = Locals::default();
            }
            (0, 0xa) => {
                locals.expand_range();
                let usage = locals.usages.first().copied();
                if raw == 0x01 && usage == Some((PAGE, LAMP_ARRAY)) {
                    found_application = true;
                }
                collections.push(Collection { kind: raw, usage });
                locals = Locals::default();
            }
            (0, 0xc) => {
                collections
                    .pop()
                    .ok_or("end collection without a collection")?;
                locals = Locals::default();
            }
            (0, _) => locals = Locals::default(),
            // Global items.
            (1, 0x0) => globals.page = raw as u16,
            (1, 0x1) => globals.logical_min = sign_extend(raw, size),
            (1, 0x2) => globals.logical_max = (raw, size),
            (1, 0x7) => globals.report_size = raw,
            (1, 0x8) => {
                if raw == 0 || raw > 0xff {
                    return Err(format!("invalid report id {raw}"));
                }
                globals.report_id = raw as u8;
            }
            (1, 0x9) => globals.report_count = raw,
            (1, 0xa) => {
                if stack.len() >= 64 {
                    return Err("push nested too deeply".into());
                }
                stack.push(globals);
            }
            (1, 0xb) => globals = stack.pop().ok_or("pop without push")?,
            (1, _) => {}
            // Local items.
            (2, 0x0..=0x2) => {
                let usage = if size == 4 {
                    ((raw >> 16) as u16, raw as u16)
                } else {
                    (globals.page, raw as u16)
                };
                match tag {
                    0x0 => locals.usages.push(usage),
                    0x1 => locals.min = Some(usage),
                    _ => locals.max = Some(usage),
                }
                locals.expand_range();
            }
            _ => {}
        }
    }

    if !found_application {
        return Err("no LampArray (0x59/0x01) application collection".into());
    }
    build(fields, &cursors, &lamp_reports)
}

fn role_name(role: u16) -> &'static str {
    match role {
        ATTRIBUTES_REPORT => "attributes report",
        REQUEST_REPORT => "attributes request report",
        RESPONSE_REPORT => "attributes response report",
        MULTI_UPDATE_REPORT => "multi-update report",
        RANGE_UPDATE_REPORT => "range-update report",
        _ => "control report",
    }
}

/// Role of a report whose fields sit outside any role collection, from its usages.
fn guess_role(usages: &[u16]) -> Option<u16> {
    let has = |u: u16| usages.contains(&u);
    if has(AUTONOMOUS_MODE) {
        Some(CONTROL_REPORT)
    } else if has(LAMP_ID_START) {
        Some(RANGE_UPDATE_REPORT)
    } else if has(RED) {
        Some(MULTI_UPDATE_REPORT)
    } else if has(POSITION_X) || has(RED_LEVELS) {
        Some(RESPONSE_REPORT)
    } else if has(BOX_WIDTH) {
        Some(ATTRIBUTES_REPORT)
    } else if has(LAMP_ID) {
        Some(REQUEST_REPORT)
    } else {
        None
    }
}

fn build(
    fields: Vec<RawField>,
    cursors: &BTreeMap<(ReportKind, u8), u32>,
    lamp_reports: &BTreeSet<(ReportKind, u8)>,
) -> Result<FieldMap, String> {
    // Group by report, keeping the order of first appearance.
    let mut order: Vec<(ReportKind, u8)> = Vec::new();
    let mut groups: BTreeMap<(ReportKind, u8), Vec<RawField>> = BTreeMap::new();
    for field in fields {
        let key = (field.kind, field.id);
        if !groups.contains_key(&key) {
            order.push(key);
        }
        groups.entry(key).or_default().push(field);
    }

    let mut reports: Vec<Report> = Vec::new();
    for key in order {
        let raw = groups.remove(&key).unwrap_or_default();
        let mut roles: Vec<u16> = raw.iter().filter_map(|f| f.role).collect();
        roles.dedup();
        let role = match roles.as_slice() {
            [] => {
                let usages: Vec<u16> = raw.iter().map(|f| f.usage).collect();
                match guess_role(&usages) {
                    Some(role) => role,
                    None => continue,
                }
            }
            [role] => *role,
            _ => return Err(format!("report {} mixes several LampArray reports", key.1)),
        };
        let mut merged: Vec<Field> = Vec::new();
        for f in &raw {
            match merged.iter_mut().find(|m| m.usage == f.usage) {
                Some(m) => {
                    if m.bit_size != f.size {
                        return Err(format!(
                            "usage 0x{:02X} has two sizes in report {}",
                            f.usage, f.id
                        ));
                    }
                    m.offsets.push(f.offset);
                    m.count += 1;
                }
                None => merged.push(Field {
                    usage: f.usage,
                    report_id: f.id,
                    kind: f.kind,
                    bit_offset: f.offset,
                    bit_size: f.size,
                    count: 1,
                    offsets: vec![f.offset],
                    logical_min: f.logical_min,
                    logical_max: f.logical_max,
                }),
            }
        }
        let bits = cursors.get(&key).copied().unwrap_or(0);
        reports.push(Report {
            role,
            id: key.1,
            kind: key.0,
            len: 1 + bits.div_ceil(8) as usize,
            fields: merged,
        });
    }

    // One report per role: a feature report wins over an input or output one.
    let mut pick = |role: u16| -> Option<Report> {
        let index = reports
            .iter()
            .position(|r| r.role == role && r.kind == ReportKind::Feature)
            .or_else(|| reports.iter().position(|r| r.role == role))?;
        Some(reports.remove(index))
    };
    let mut found: BTreeMap<u16, Report> = BTreeMap::new();
    for role in ROLES {
        if let Some(report) = pick(role) {
            found.insert(role, report);
        }
    }

    let mut missing: Vec<String> = Vec::new();
    for (role, required) in REQUIRED {
        match found.get(&role) {
            None => missing.push(format!("{} (0x{role:02X})", role_name(role))),
            Some(report) => {
                for &usage in required {
                    if report.field(usage).is_none() {
                        missing.push(format!("usage 0x{usage:02X} in the {}", role_name(role)));
                    }
                }
            }
        }
    }
    if !missing.is_empty() {
        return Err(format!("descriptor lacks {}", missing.join(", ")));
    }
    for report in found.values() {
        for field in &report.fields {
            if field.bit_size == 0 || field.bit_size > 32 {
                return Err(format!(
                    "usage 0x{:02X} in the {} is {} bits wide",
                    field.usage,
                    role_name(report.role),
                    field.bit_size
                ));
            }
        }
        let readable = matches!(report.role, ATTRIBUTES_REPORT | RESPONSE_REPORT);
        if readable && report.kind != ReportKind::Feature {
            return Err(format!(
                "the {} is not a feature report",
                role_name(report.role)
            ));
        }
        if !readable && report.kind == ReportKind::Input {
            return Err(format!("the {} is an input report", role_name(report.role)));
        }
    }

    let take = |found: &mut BTreeMap<u16, Report>, role| found.remove(&role).expect("checked");
    let attributes = take(&mut found, ATTRIBUTES_REPORT);
    let request = take(&mut found, REQUEST_REPORT);
    let response = take(&mut found, RESPONSE_REPORT);
    let multi = take(&mut found, MULTI_UPDATE_REPORT);
    let range = take(&mut found, RANGE_UPDATE_REPORT);
    let control = take(&mut found, CONTROL_REPORT);

    let slots = |usage: u16| multi.field(usage).map_or(usize::MAX, |f| f.count);
    let mut batch = slots(LAMP_ID)
        .min(slots(RED))
        .min(slots(GREEN))
        .min(slots(BLUE));
    if let Some(intensity) = multi.field(INTENSITY) {
        batch = batch.min(intensity.count);
    }
    if let Some(count) = multi.field(LAMP_COUNT).filter(|f| f.logical_max > 0) {
        batch = batch.min(usize::try_from(count.logical_max).unwrap_or(usize::MAX));
    }
    if batch == 0 || batch == usize::MAX {
        return Err("the multi-update report has no lamp slots".into());
    }

    let feature_len = lamp_reports
        .iter()
        .filter(|(kind, _)| *kind == ReportKind::Feature)
        .map(|key| 1 + cursors.get(key).copied().unwrap_or(0).div_ceil(8) as usize)
        .max()
        .unwrap_or(1);

    Ok(FieldMap {
        attributes,
        request,
        response,
        multi,
        range,
        control,
        batch,
        feature_len,
    })
}

/// Reads an unsigned little-endian bit field. `None` when it lies beyond `bytes`.
pub fn get_bits(bytes: &[u8], bit_offset: u32, bit_size: u32) -> Option<u32> {
    let mut value = 0u64;
    for bit in 0..bit_size {
        let at = bit_offset + bit;
        let byte = *bytes.get((at / 8) as usize)?;
        if (byte >> (at % 8)) & 1 != 0 {
            value |= 1 << bit;
        }
    }
    Some(value as u32)
}

/// Writes an unsigned little-endian bit field; bits beyond `bytes` are dropped.
pub fn put_bits(bytes: &mut [u8], bit_offset: u32, bit_size: u32, value: u32) {
    for bit in 0..bit_size.min(32) {
        let at = bit_offset + bit;
        let Some(byte) = bytes.get_mut((at / 8) as usize) else {
            return;
        };
        let mask = 1u8 << (at % 8);
        if (value >> bit) & 1 != 0 {
            *byte |= mask;
        } else {
            *byte &= !mask;
        }
    }
}

/// Microsoft's reference LampArray report descriptor (292 bytes), re-typed as test
/// data from github.com/microsoft/ArduinoHidForWindows, `src/LampArrayReportDescriptor.h`
/// (MIT licence, Copyright (c) Microsoft Corporation). Also the layout the dry run
/// assumes.
#[rustfmt::skip]
pub const REFERENCE: [u8; 292] = [
    0x05, 0x59, 0x09, 0x01, 0xA1, 0x01,
    // Report 1: LampArrayAttributesReport.
    0x85, 0x01, 0x09, 0x02, 0xA1, 0x02,
    0x09, 0x03, 0x15, 0x00, 0x27, 0xFF, 0xFF, 0x00, 0x00, 0x95, 0x01, 0x75, 0x10, 0xB1, 0x03,
    0x09, 0x04, 0x09, 0x05, 0x09, 0x06, 0x09, 0x07, 0x09, 0x08,
    0x27, 0xFF, 0xFF, 0xFF, 0x7F, 0x95, 0x05, 0x75, 0x20, 0xB1, 0x03,
    0xC0,
    // Report 2: LampAttributesRequestReport.
    0x85, 0x02, 0x09, 0x20, 0xA1, 0x02,
    0x09, 0x21, 0x27, 0xFF, 0xFF, 0x00, 0x00, 0x95, 0x01, 0x75, 0x10, 0xB1, 0x02,
    0xC0,
    // Report 3: LampAttributesResponseReport.
    0x85, 0x03, 0x09, 0x22, 0xA1, 0x02,
    0x09, 0x21, 0xB1, 0x02,
    0x09, 0x23, 0x09, 0x24, 0x09, 0x25, 0x09, 0x27, 0x09, 0x26,
    0x27, 0xFF, 0xFF, 0xFF, 0x7F, 0x95, 0x05, 0x75, 0x20, 0xB1, 0x02,
    0x09, 0x28, 0x09, 0x29, 0x09, 0x2A, 0x09, 0x2B, 0x09, 0x2C, 0x09, 0x2D,
    0x26, 0xFF, 0x00, 0x95, 0x06, 0x75, 0x08, 0xB1, 0x02,
    0xC0,
    // Report 4: LampMultiUpdateReport (8 lamps).
    0x85, 0x04, 0x09, 0x50, 0xA1, 0x02,
    0x09, 0x03, 0x25, 0x08, 0x95, 0x01, 0xB1, 0x02,
    0x09, 0x55, 0x25, 0x01, 0xB1, 0x02,
    0x09, 0x21, 0x27, 0xFF, 0xFF, 0x00, 0x00, 0x95, 0x08, 0x75, 0x10, 0xB1, 0x02,
    0x09, 0x51, 0x09, 0x52, 0x09, 0x53, 0x09, 0x54,
    0x09, 0x51, 0x09, 0x52, 0x09, 0x53, 0x09, 0x54,
    0x09, 0x51, 0x09, 0x52, 0x09, 0x53, 0x09, 0x54,
    0x09, 0x51, 0x09, 0x52, 0x09, 0x53, 0x09, 0x54,
    0x09, 0x51, 0x09, 0x52, 0x09, 0x53, 0x09, 0x54,
    0x09, 0x51, 0x09, 0x52, 0x09, 0x53, 0x09, 0x54,
    0x09, 0x51, 0x09, 0x52, 0x09, 0x53, 0x09, 0x54,
    0x09, 0x51, 0x09, 0x52, 0x09, 0x53, 0x09, 0x54,
    0x26, 0xFF, 0x00, 0x95, 0x20, 0x75, 0x08, 0xB1, 0x02,
    0xC0,
    // Report 5: LampRangeUpdateReport.
    0x85, 0x05, 0x09, 0x60, 0xA1, 0x02,
    0x09, 0x55, 0x25, 0x01, 0x95, 0x01, 0xB1, 0x02,
    0x09, 0x61, 0x09, 0x62, 0x27, 0xFF, 0xFF, 0x00, 0x00, 0x95, 0x02, 0x75, 0x10, 0xB1, 0x02,
    0x09, 0x51, 0x09, 0x52, 0x09, 0x53, 0x09, 0x54,
    0x26, 0xFF, 0x00, 0x95, 0x04, 0x75, 0x08, 0xB1, 0x02,
    0xC0,
    // Report 6: LampArrayControlReport.
    0x85, 0x06, 0x09, 0x70, 0xA1, 0x02,
    0x09, 0x71, 0x25, 0x01, 0x95, 0x01, 0xB1, 0x02,
    0xC0,
    0xC0,
];

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn offsets(report: &Report, usage: u16) -> (Vec<u32>, u32, i64, i64) {
        let f = report
            .field(usage)
            .unwrap_or_else(|| panic!("0x{usage:02X}"));
        assert_eq!(f.count, f.offsets.len());
        assert_eq!(f.bit_offset, f.offsets[0]);
        assert_eq!(f.report_id, report.id);
        assert_eq!(f.kind, report.kind);
        (f.offsets.clone(), f.bit_size, f.logical_min, f.logical_max)
    }

    #[test]
    fn reference_descriptor_parses_to_the_expected_field_map() {
        let map = parse(&REFERENCE).unwrap();
        let ids: Vec<(u8, ReportKind, usize)> = [
            &map.attributes,
            &map.request,
            &map.response,
            &map.multi,
            &map.range,
            &map.control,
        ]
        .iter()
        .map(|r| (r.id, r.kind, r.len))
        .collect();
        use ReportKind::Feature as F;
        // Lengths from the header's table plus the id byte.
        assert_eq!(
            ids,
            vec![
                (1, F, 23),
                (2, F, 3),
                (3, F, 29),
                (4, F, 51),
                (5, F, 10),
                (6, F, 2)
            ]
        );
        assert_eq!(map.batch, 8);
        assert_eq!(map.feature_len, 51);
        assert!(map.has_intensity());

        let a = &map.attributes;
        assert_eq!(offsets(a, LAMP_COUNT), (vec![0], 16, 0, 65535));
        for (i, usage) in [BOX_WIDTH, BOX_HEIGHT, BOX_DEPTH, KIND, MIN_UPDATE_INTERVAL]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                offsets(a, usage),
                (vec![16 + 32 * i as u32], 32, 0, 0x7fff_ffff)
            );
        }

        assert_eq!(offsets(&map.request, LAMP_ID), (vec![0], 16, 0, 65535));

        let r = &map.response;
        assert_eq!(offsets(r, LAMP_ID), (vec![0], 16, 0, 65535));
        // Latency (0x27) precedes purposes (0x26) in the reference.
        for (i, usage) in [POSITION_X, POSITION_Y, POSITION_Z, UPDATE_LATENCY, PURPOSES]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                offsets(r, usage),
                (vec![16 + 32 * i as u32], 32, 0, 0x7fff_ffff)
            );
        }
        for (i, usage) in [
            RED_LEVELS,
            GREEN_LEVELS,
            BLUE_LEVELS,
            INTENSITY_LEVELS,
            PROGRAMMABLE,
            INPUT_BINDING,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(offsets(r, usage), (vec![176 + 8 * i as u32], 8, 0, 255));
        }

        let m = &map.multi;
        assert_eq!(offsets(m, LAMP_COUNT), (vec![0], 8, 0, 8));
        assert_eq!(offsets(m, UPDATE_FLAGS), (vec![8], 8, 0, 1));
        let ids: Vec<u32> = (0..8).map(|i| 16 + 16 * i).collect();
        assert_eq!(offsets(m, LAMP_ID), (ids, 16, 0, 65535));
        for (c, usage) in [RED, GREEN, BLUE, INTENSITY].into_iter().enumerate() {
            let slots: Vec<u32> = (0..8).map(|i| 144 + 32 * i + 8 * c as u32).collect();
            assert_eq!(offsets(m, usage), (slots, 8, 0, 255));
        }

        let g = &map.range;
        assert_eq!(offsets(g, UPDATE_FLAGS), (vec![0], 8, 0, 1));
        assert_eq!(offsets(g, LAMP_ID_START), (vec![8], 16, 0, 65535));
        assert_eq!(offsets(g, LAMP_ID_END), (vec![24], 16, 0, 65535));
        for (c, usage) in [RED, GREEN, BLUE, INTENSITY].into_iter().enumerate() {
            assert_eq!(offsets(g, usage), (vec![40 + 8 * c as u32], 8, 0, 255));
        }

        // The control field inherits ReportSize 8 from the range report: one byte.
        assert_eq!(offsets(&map.control, AUTONOMOUS_MODE), (vec![0], 8, 0, 1));
    }

    /// Builds a descriptor shaped like the reference, with other ids, `batch` lamps per
    /// multi update declared with usage ranges, 32-bit extended usages for the control
    /// report, padding, push/pop and optionally no intensity.
    pub(crate) fn custom_descriptor(ids: [u8; 6], batch: u8, intensity: bool) -> Vec<u8> {
        let mut d = vec![0x05, 0x59, 0x09, 0x01, 0xA1, 0x01];
        // Attributes, with a vendor field in front and padding at the end.
        d.extend([0x85, ids[0], 0x09, 0x02, 0xA1, 0x02]);
        d.extend([
            0xA4, 0x06, 0x00, 0xFF, 0x09, 0x01, 0x75, 0x08, 0x95, 0x01, 0xB1, 0x02, 0xB4,
        ]);
        d.extend([
            0x09, 0x03, 0x15, 0x00, 0x27, 0xFF, 0xFF, 0x00, 0x00, 0x95, 0x01, 0x75, 0x10, 0xB1,
            0x03,
        ]);
        d.extend([
            0x19, 0x04, 0x29, 0x08, 0x27, 0xFF, 0xFF, 0xFF, 0x7F, 0x95, 0x05, 0x75, 0x20, 0xB1,
            0x03,
        ]);
        d.extend([0x75, 0x04, 0x95, 0x01, 0xB1, 0x01, 0xC0]);
        // Request.
        d.extend([
            0x85, ids[1], 0x09, 0x20, 0xA1, 0x02, 0x09, 0x21, 0x27, 0xFF, 0xFF, 0x00, 0x00,
        ]);
        d.extend([0x95, 0x01, 0x75, 0x10, 0xB1, 0x02, 0xC0]);
        // Response: LampId, positions, levels; no latency, purposes or input binding.
        d.extend([0x85, ids[2], 0x09, 0x22, 0xA1, 0x02, 0x09, 0x21, 0xB1, 0x02]);
        d.extend([
            0x19, 0x23, 0x29, 0x25, 0x27, 0xFF, 0xFF, 0xFF, 0x7F, 0x95, 0x03, 0x75, 0x20, 0xB1,
            0x02,
        ]);
        d.extend([
            0x19, 0x28, 0x29, 0x2C, 0x26, 0xFF, 0x00, 0x95, 0x05, 0x75, 0x08, 0xB1, 0x02, 0xC0,
        ]);
        // Multi update.
        d.extend([0x85, ids[3], 0x09, 0x50, 0xA1, 0x02]);
        d.extend([0x09, 0x03, 0x25, batch, 0x75, 0x08, 0x95, 0x01, 0xB1, 0x02]);
        d.extend([0x09, 0x55, 0x25, 0x01, 0xB1, 0x02]);
        d.extend([
            0x09, 0x21, 0x27, 0xFF, 0xFF, 0x00, 0x00, 0x95, batch, 0x75, 0x10, 0xB1, 0x02,
        ]);
        let last = if intensity { 0x54 } else { 0x53 };
        let channels = if intensity { 4 } else { 3 };
        for _ in 0..batch {
            d.extend([
                0x19, 0x51, 0x29, last, 0x26, 0xFF, 0x00, 0x95, channels, 0x75, 0x08, 0xB1, 0x02,
            ]);
        }
        d.push(0xC0);
        // Range update.
        d.extend([
            0x85, ids[4], 0x09, 0x60, 0xA1, 0x02, 0x09, 0x55, 0x25, 0x01, 0x75, 0x08, 0x95, 0x01,
            0xB1, 0x02,
        ]);
        d.extend([
            0x09, 0x61, 0x09, 0x62, 0x27, 0xFF, 0xFF, 0x00, 0x00, 0x95, 0x02, 0x75, 0x10, 0xB1,
            0x02,
        ]);
        d.extend([
            0x19, 0x51, 0x29, last, 0x26, 0xFF, 0x00, 0x95, channels, 0x75, 0x08, 0xB1, 0x02, 0xC0,
        ]);
        // Control, with an extended usage.
        d.extend([0x85, ids[5], 0x0B, 0x70, 0x00, 0x59, 0x00, 0xA1, 0x02]);
        d.extend([
            0x0B, 0x71, 0x00, 0x59, 0x00, 0x15, 0x00, 0x25, 0x01, 0x75, 0x01, 0x95, 0x01, 0xB1,
            0x02,
        ]);
        d.extend([0x75, 0x07, 0xB1, 0x03, 0xC0, 0xC0]);
        d
    }

    #[test]
    fn other_report_ids_and_a_16_lamp_batch_parse() {
        let ids = [0x21, 0x22, 0x23, 0x30, 0x31, 0x40];
        let map = parse(&custom_descriptor(ids, 16, true)).unwrap();
        assert_eq!(map.batch, 16);
        assert_eq!(
            [
                map.attributes.id,
                map.request.id,
                map.response.id,
                map.multi.id,
                map.range.id,
                map.control.id
            ],
            ids
        );
        // Vendor byte in front of the attributes shifts them by 8 bits; padding adds 4.
        let a = &map.attributes;
        assert_eq!(offsets(a, LAMP_COUNT).0, vec![8]);
        assert_eq!(offsets(a, MIN_UPDATE_INTERVAL).0, vec![24 + 4 * 32]);
        assert_eq!(a.len, 1 + (8 + 16 + 160 + 4u32).div_ceil(8) as usize);
        let m = &map.multi;
        assert_eq!(m.len, 1 + 2 + 16 * 2 + 16 * 4);
        assert_eq!(offsets(m, LAMP_ID).0.len(), 16);
        assert_eq!(offsets(m, BLUE).0[15], 16 + 16 * 16 + 15 * 32 + 16);
        assert_eq!(offsets(m, LAMP_COUNT).3, 16);
        let r = &map.response;
        assert!(r.field(PURPOSES).is_none() && r.field(UPDATE_LATENCY).is_none());
        assert_eq!(offsets(r, PROGRAMMABLE).0, vec![16 + 96 + 32]);
        // The 1-bit control field and its 7-bit pad make one byte.
        assert_eq!(offsets(&map.control, AUTONOMOUS_MODE), (vec![0], 1, 0, 1));
        assert_eq!(map.control.len, 2);
        assert_eq!(map.feature_len, m.len);

        // Without intensity: 3 bytes per lamp.
        let map = parse(&custom_descriptor(ids, 16, false)).unwrap();
        assert!(!map.has_intensity());
        assert_eq!(map.multi.len, 1 + 2 + 16 * 2 + 16 * 3);
        assert_eq!(map.batch, 16);
    }

    #[test]
    fn missing_required_usages_are_named() {
        // Drop the control report: cut the descriptor before it and close the collection.
        let full = custom_descriptor([1, 2, 3, 4, 5, 6], 8, true);
        let control = full.windows(2).rposition(|w| w == [0x85, 6]).unwrap();
        let mut cut = full[..control].to_vec();
        cut.push(0xC0);
        let error = parse(&cut).unwrap_err();
        assert!(error.contains("control report (0x70)"), "{error}");

        // A multi update without LampIds.
        let mut no_ids = REFERENCE.to_vec();
        let at = no_ids
            .windows(4)
            .position(|w| w == [0x09, 0x21, 0x27, 0xFF])
            .unwrap();
        let at = at
            + 2
            + no_ids[at + 2..]
                .windows(4)
                .position(|w| w == [0x09, 0x21, 0x27, 0xFF])
                .unwrap();
        no_ids[at + 1] = 0x56; // LampId -> an undefined usage
        let error = parse(&no_ids).unwrap_err();
        assert!(
            error.contains("usage 0x21 in the multi-update report"),
            "{error}"
        );

        // No LampArray collection at all.
        assert!(parse(&[0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0xC0]).is_err());
        // Truncated item.
        assert!(parse(&[0x05]).is_err());
        assert!(parse(&REFERENCE[..100]).is_err());
    }

    #[test]
    fn hostile_descriptors_never_panic() {
        let mut seed = 0x1234_5678u32;
        for _ in 0..2000 {
            let mut bytes = REFERENCE.to_vec();
            for _ in 0..4 {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let at = seed as usize % bytes.len();
                bytes[at] = (seed >> 8) as u8;
            }
            let _ = parse(&bytes);
            let len = seed as usize % bytes.len();
            let _ = parse(&bytes[..len]);
        }
        // A huge report count is refused, not allocated.
        let mut huge = REFERENCE.to_vec();
        let at = huge.windows(2).position(|w| w == [0x95, 0x20]).unwrap();
        huge[at] = 0x97; // ReportCount, 4 bytes
        huge.splice(at + 1..at + 2, [0xFF, 0xFF, 0xFF, 0x7F]);
        assert!(parse(&huge).is_err());
    }

    #[test]
    fn bit_fields_round_trip() {
        let mut buf = [0u8; 6];
        put_bits(&mut buf, 3, 12, 0xabc);
        assert_eq!(get_bits(&buf, 3, 12), Some(0xabc));
        put_bits(&mut buf, 16, 32, 0xdead_beef);
        assert_eq!(get_bits(&buf, 16, 32), Some(0xdead_beef));
        assert_eq!(get_bits(&buf, 3, 12), Some(0xabc));
        assert_eq!(get_bits(&buf, 40, 16), None);
        put_bits(&mut buf, 40, 16, 0xffff); // partly beyond: no panic
        assert_eq!(buf[5], 0xff);
    }
}
