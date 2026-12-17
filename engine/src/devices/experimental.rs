//! Experimental descriptor rows (ADR-024, PLAN D2). Matched only while
//! `ScanOptions::experimental` is on. Every id, selector, transaction id and matrix size
//! below is restated from docs/protocols/experimental-candidates.md (section 7 lists what
//! was implemented and what was left out, and why). No row shares a VID:PID with a
//! verified row, so an experimental row never shadows a verified one.

use super::asus_aura;
use super::logitech::{self, ColorLedLayout};
use super::razer::{LED_BACKLIGHT, LED_ZERO, MatrixLayout};
use super::{ANY_INTERFACE, ANY_VENDOR_PAGE, Descriptor, Family, PartSpec, Tier};
use chroma_core::Kind;

// Desk-canvas defaults for generated parts (points come from the matrix size).
const MOUSE: PartSpec = PartSpec {
    key: "mouse",
    name: "Mouse",
    kind: Kind::Mouse,
    home: [0.76, 0.79],
    extent: [0.075, 0.21],
    spread: [0.041, 0.07],
    points: &[],
};
const KEYBOARD: PartSpec = PartSpec {
    key: "keys",
    name: "Keyboard",
    kind: Kind::Keyboard,
    home: [0.42, 0.79],
    extent: [0.46, 0.21],
    spread: [0.025, 0.05],
    points: &[],
};
const KEYPAD: PartSpec = PartSpec {
    key: "keys",
    name: "Keypad",
    kind: Kind::Keyboard,
    home: [0.12, 0.79],
    extent: [0.14, 0.18],
    spread: [0.03, 0.05],
    points: &[],
};
const MOUSE_MAT: PartSpec = PartSpec {
    key: "mat",
    name: "Mouse mat",
    kind: Kind::Generic,
    home: [0.76, 0.79],
    extent: [0.24, 0.2],
    spread: [0.04, 0.07],
    points: &[],
};
const STAND: PartSpec = PartSpec {
    key: "stand",
    name: "Stand",
    kind: Kind::Generic,
    home: [0.92, 0.6],
    extent: [0.07, 0.2],
    spread: [0.04, 0.07],
    points: &[],
};

/// Interface / usage page / usage selectors as written in the candidates table.
const MOUSE_COLLECTION: (i32, u16, u16) = (0, 0x0001, 0x0002); // 0/01/02
const KEYBOARD_IF2: (i32, u16, u16) = (2, 0x0001, 0x0002); // 2/01/02
const CONSUMER_IF3: (i32, u16, u16) = (3, 0x000c, 0x0001); // 3/0C/01
const CONSUMER_IF0: (i32, u16, u16) = (0, 0x000c, 0x0001); // 0/0C/01

/// One Razer extended-matrix row.
macro_rules! razer {
    ($model:literal, $name:literal, $kind:expr, $pid:literal, $sel:expr,
     tid $tid:literal, $rows:literal x $cols:literal, $led:expr, $part:expr) => {
        Descriptor {
            model: $model,
            name: $name,
            vendor: "Razer",
            kind: $kind,
            vid: 0x1532,
            pid: $pid,
            interface: $sel.0,
            usage_page: $sel.1,
            usage: $sel.2,
            family: Family::RazerMatrix(&MatrixLayout {
                part: $part,
                transaction: $tid,
                rows: $rows,
                columns: $cols,
                led: $led,
            }),
            tier: Tier::Experimental,
        }
    };
}

/// One ASUS Aura USB mainboard-class row. OpenRGB registers these PIDs on VID:PID
/// alone, so any vendor-defined collection of the device is matched.
macro_rules! aura {
    ($model:literal, $name:literal, $pid:literal) => {
        Descriptor {
            model: $model,
            name: $name,
            vendor: "ASUS",
            kind: Kind::Motherboard,
            vid: 0x0b05,
            pid: $pid,
            interface: ANY_INTERFACE,
            usage_page: ANY_VENDOR_PAGE,
            usage: 0,
            family: Family::AsusAura(&asus_aura::MAINBOARD),
            tier: Tier::Experimental,
        }
    };
}

/// One Logitech HID++ 2.0 wired row on the long-report collection (0xFF00 / 0x0002).
macro_rules! logitech {
    ($model:literal, $name:literal, $kind:expr, $pid:literal, $interface:expr, $layout:expr) => {
        Descriptor {
            model: $model,
            name: $name,
            vendor: "Logitech",
            kind: $kind,
            vid: 0x046d,
            pid: $pid,
            interface: $interface,
            usage_page: 0xff00,
            usage: 0x0002,
            family: Family::LogitechColorLed($layout),
            tier: Tier::Experimental,
        }
    };
}

static LOGITECH_MOUSE: ColorLedLayout = ColorLedLayout {
    part: logitech::ZONES_MOUSE,
};
static LOGITECH_KEYBOARD: ColorLedLayout = ColorLedLayout {
    part: logitech::ZONES_KEYBOARD,
};

pub(crate) static ROWS: [Descriptor; 55] = [
    // --- Razer mice (candidates 1.2) ---
    razer!("razer-basilisk-v3-pro", "Razer Basilisk V3 Pro (wired)", Kind::Mouse, 0x00aa,
        MOUSE_COLLECTION, tid 0x1f, 1 x 13, LED_ZERO, MOUSE),
    razer!("razer-basilisk-v3-pro-35k", "Razer Basilisk V3 Pro 35K (wired)", Kind::Mouse, 0x00cc,
        MOUSE_COLLECTION, tid 0x1f, 1 x 13, LED_ZERO, MOUSE),
    razer!("razer-basilisk-v3-x-hyperspeed", "Razer Basilisk V3 X HyperSpeed", Kind::Mouse,
        0x00b9, MOUSE_COLLECTION, tid 0x1f, 1 x 1, LED_ZERO, MOUSE),
    razer!("razer-basilisk-ultimate", "Razer Basilisk Ultimate (wired)", Kind::Mouse, 0x0086,
        MOUSE_COLLECTION, tid 0x1f, 1 x 14, LED_ZERO, MOUSE),
    razer!("razer-basilisk", "Razer Basilisk", Kind::Mouse, 0x0064,
        MOUSE_COLLECTION, tid 0x3f, 1 x 2, LED_BACKLIGHT, MOUSE),
    razer!("razer-cobra-pro", "Razer Cobra Pro (wired)", Kind::Mouse, 0x00af,
        MOUSE_COLLECTION, tid 0x1f, 1 x 11, LED_ZERO, MOUSE),
    razer!("razer-deathadder-v2-pro", "Razer DeathAdder V2 Pro (wired)", Kind::Mouse, 0x007c,
        MOUSE_COLLECTION, tid 0x3f, 1 x 1, LED_BACKLIGHT, MOUSE),
    razer!("razer-deathadder-elite", "Razer DeathAdder Elite", Kind::Mouse, 0x005c,
        MOUSE_COLLECTION, tid 0x3f, 1 x 2, LED_ZERO, MOUSE),
    razer!("razer-naga-pro", "Razer Naga Pro (wired)", Kind::Mouse, 0x008f,
        MOUSE_COLLECTION, tid 0x1f, 1 x 3, LED_BACKLIGHT, MOUSE),
    razer!("razer-mamba-elite", "Razer Mamba Elite", Kind::Mouse, 0x006c,
        MOUSE_COLLECTION, tid 0x1f, 1 x 20, LED_ZERO, MOUSE),
    razer!("razer-lancehead-2019", "Razer Lancehead 2019 (wired)", Kind::Mouse, 0x0070,
        MOUSE_COLLECTION, tid 0x3f, 1 x 16, LED_BACKLIGHT, MOUSE),
    // --- Razer keyboards and keypads (candidates 1.3) ---
    razer!("razer-blackwidow-v3", "Razer BlackWidow V3", Kind::Keyboard, 0x024e,
        CONSUMER_IF3, tid 0x3f, 6 x 22, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-blackwidow-v3-tkl", "Razer BlackWidow V3 TKL", Kind::Keyboard, 0x0a24,
        KEYBOARD_IF2, tid 0x3f, 6 x 18, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-blackwidow-v3-pro", "Razer BlackWidow V3 Pro (wired)", Kind::Keyboard, 0x025a,
        KEYBOARD_IF2, tid 0x3f, 6 x 22, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-blackwidow-v3-mini", "Razer BlackWidow V3 Mini (wired)", Kind::Keyboard,
        0x0258, CONSUMER_IF3, tid 0x1f, 5 x 16, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-blackwidow-v4", "Razer BlackWidow V4", Kind::Keyboard, 0x0287,
        CONSUMER_IF3, tid 0x1f, 8 x 23, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-blackwidow-v4-pro", "Razer BlackWidow V4 Pro", Kind::Keyboard, 0x028d,
        CONSUMER_IF3, tid 0x1f, 8 x 23, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-blackwidow-v4-x", "Razer BlackWidow V4 X", Kind::Keyboard, 0x0293,
        KEYBOARD_IF2, tid 0x1f, 6 x 22, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-blackwidow-v4-tkl", "Razer BlackWidow V4 TKL (wired)", Kind::Keyboard, 0x02d7,
        CONSUMER_IF3, tid 0x1f, 6 x 18, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-blackwidow-v4-low-profile-tkl", "Razer BlackWidow V4 Low Profile TKL (wired)",
        Kind::Keyboard, 0x02d4, CONSUMER_IF3, tid 0x1f, 6 x 18, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-blackwidow-elite", "Razer BlackWidow Elite", Kind::Keyboard, 0x0228,
        KEYBOARD_IF2, tid 0x1f, 6 x 22, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-huntsman", "Razer Huntsman", Kind::Keyboard, 0x0227,
        KEYBOARD_IF2, tid 0x3f, 6 x 22, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-huntsman-elite", "Razer Huntsman Elite", Kind::Keyboard, 0x0226,
        KEYBOARD_IF2, tid 0x3f, 9 x 22, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-huntsman-te", "Razer Huntsman Tournament Edition", Kind::Keyboard, 0x0243,
        KEYBOARD_IF2, tid 0x3f, 6 x 18, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-huntsman-mini", "Razer Huntsman Mini", Kind::Keyboard, 0x0257,
        KEYBOARD_IF2, tid 0x3f, 5 x 15, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-huntsman-mini-analog", "Razer Huntsman Mini Analog", Kind::Keyboard, 0x0282,
        CONSUMER_IF3, tid 0x1f, 5 x 15, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-cynosa-chroma", "Razer Cynosa Chroma", Kind::Keyboard, 0x022a,
        KEYBOARD_IF2, tid 0x3f, 6 x 22, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-cynosa-v2", "Razer Cynosa V2", Kind::Keyboard, 0x025e,
        KEYBOARD_IF2, tid 0x1f, 6 x 22, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-ornata-chroma", "Razer Ornata Chroma", Kind::Keyboard, 0x021e,
        KEYBOARD_IF2, tid 0x3f, 6 x 22, LED_BACKLIGHT, KEYBOARD),
    razer!("razer-deathstalker-v2-pro-tkl", "Razer DeathStalker V2 Pro TKL (wired)",
        Kind::Keyboard, 0x0298, CONSUMER_IF3, tid 0x1f, 6 x 17, LED_ZERO, KEYBOARD),
    razer!("razer-tartarus-v2", "Razer Tartarus V2", Kind::Keyboard, 0x022b,
        KEYBOARD_IF2, tid 0x1f, 4 x 6, LED_ZERO, KEYPAD),
    razer!("razer-tartarus-pro", "Razer Tartarus Pro", Kind::Keyboard, 0x0244,
        KEYBOARD_IF2, tid 0x1f, 1 x 21, LED_ZERO, KEYPAD),
    // --- Razer mouse mats (candidates 1.4, opened at 0/01/02) ---
    razer!("razer-firefly-v2", "Razer Firefly V2", Kind::Generic, 0x0c04,
        MOUSE_COLLECTION, tid 0x3f, 1 x 19, LED_ZERO, MOUSE_MAT),
    razer!("razer-firefly-v2-pro", "Razer Firefly V2 Pro", Kind::Generic, 0x0c08,
        MOUSE_COLLECTION, tid 0x1f, 1 x 17, LED_ZERO, MOUSE_MAT),
    razer!("razer-goliathus-chroma", "Razer Goliathus Chroma", Kind::Generic, 0x0c01,
        MOUSE_COLLECTION, tid 0x3f, 1 x 1, LED_ZERO, MOUSE_MAT),
    razer!("razer-goliathus-extended", "Razer Goliathus Extended", Kind::Generic, 0x0c02,
        MOUSE_COLLECTION, tid 0x3f, 1 x 1, LED_ZERO, MOUSE_MAT),
    razer!("razer-goliathus-chroma-3xl", "Razer Goliathus Chroma 3XL", Kind::Generic, 0x0c06,
        MOUSE_COLLECTION, tid 0x1f, 1 x 1, LED_ZERO, MOUSE_MAT),
    razer!("razer-strider-chroma", "Razer Strider Chroma", Kind::Generic, 0x0c05,
        MOUSE_COLLECTION, tid 0x3f, 1 x 19, LED_ZERO, MOUSE_MAT),
    // --- Razer stands, docks and accessories (candidates 1.5) ---
    razer!("razer-base-station-chroma", "Razer Base Station Chroma", Kind::Generic, 0x0f08,
        MOUSE_COLLECTION, tid 0x3f, 1 x 15, LED_ZERO, STAND),
    razer!("razer-base-station-v2-chroma", "Razer Base Station V2 Chroma", Kind::Generic, 0x0f20,
        MOUSE_COLLECTION, tid 0x1f, 1 x 8, LED_ZERO, STAND),
    razer!("razer-mouse-dock-chroma", "Razer Mouse Dock Chroma", Kind::Generic, 0x007e,
        MOUSE_COLLECTION, tid 0x3f, 1 x 1, LED_BACKLIGHT, STAND),
    razer!("razer-mouse-dock-v2-pro", "Razer Mouse Dock V2 Pro", Kind::Generic, 0x00f1,
        CONSUMER_IF3, tid 0xff, 1 x 8, LED_ZERO, STAND),
    razer!("razer-mouse-bungee-v3-chroma", "Razer Mouse Bungee V3 Chroma", Kind::Generic, 0x0f1d,
        MOUSE_COLLECTION, tid 0x1f, 1 x 8, LED_ZERO, STAND),
    razer!("razer-charging-pad-chroma", "Razer Charging Pad Chroma", Kind::Generic, 0x0f26,
        CONSUMER_IF0, tid 0x1f, 1 x 10, LED_ZERO, STAND),
    razer!("razer-laptop-stand-chroma-v2", "Razer Laptop Stand Chroma V2", Kind::Generic, 0x0f2b,
        MOUSE_COLLECTION, tid 0x1f, 1 x 15, LED_ZERO, STAND),
    // --- ASUS Aura USB, mainboard class (candidates 2) ---
    aura!(
        "asus-aura-usb-18f3",
        "ASUS Aura LED Controller (18F3)",
        0x18f3
    ),
    aura!(
        "asus-aura-usb-1939",
        "ASUS Aura LED Controller (1939)",
        0x1939
    ),
    aura!(
        "asus-aura-usb-1aa6",
        "ASUS Aura LED Controller (1AA6)",
        0x1aa6
    ),
    aura!(
        "asus-aura-usb-1bed",
        "ASUS Aura LED Controller (1BED)",
        0x1bed
    ),
    // --- Logitech HID++ 2.0 wired, colour LED effects 0x8070 (candidates 3) ---
    logitech!(
        "logitech-g502-hero",
        "Logitech G502 HERO",
        Kind::Mouse,
        0xc08b,
        1,
        &LOGITECH_MOUSE
    ),
    logitech!(
        "logitech-g502-lightspeed",
        "Logitech G502 Lightspeed (wired)",
        Kind::Mouse,
        0xc08d,
        ANY_INTERFACE,
        &LOGITECH_MOUSE
    ),
    logitech!(
        "logitech-g-pro-wireless",
        "Logitech G Pro Wireless (wired)",
        Kind::Mouse,
        0xc088,
        2,
        &LOGITECH_MOUSE
    ),
    logitech!(
        "logitech-g203-lightsync",
        "Logitech G203 Lightsync",
        Kind::Mouse,
        0xc092,
        1,
        &LOGITECH_MOUSE
    ),
    logitech!(
        "logitech-g203-lightsync-c09d",
        "Logitech G203 Lightsync",
        Kind::Mouse,
        0xc09d,
        1,
        &LOGITECH_MOUSE
    ),
    logitech!(
        "logitech-g915-tkl",
        "Logitech G915 TKL (wired)",
        Kind::Keyboard,
        0xc343,
        2,
        &LOGITECH_KEYBOARD
    ),
];

/// Rows of one family, for the per-family tests.
#[cfg(test)]
pub(crate) fn rows_of(family: fn(&Family) -> bool) -> Vec<&'static Descriptor> {
    ROWS.iter().filter(|d| family(&d.family)).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{
        DESCRIPTORS, Device, Lighting, Node, Pick, ScanOptions, TABLES, select, select_in,
    };
    use super::*;
    use crate::devices::io::MockIo;
    use chroma_core::DeviceSettings;
    use std::ffi::CString;

    fn is_razer(f: &Family) -> bool {
        matches!(f, Family::RazerMatrix(_))
    }
    fn is_asus(f: &Family) -> bool {
        matches!(f, Family::AsusAura(_))
    }
    fn is_logitech(f: &Family) -> bool {
        matches!(f, Family::LogitechColorLed(_))
    }

    /// A HID node every selector of `row` accepts.
    fn node_for(row: &Descriptor, path: &str) -> Node {
        Node {
            vid: row.vid,
            pid: row.pid,
            interface: if row.interface == ANY_INTERFACE {
                2
            } else {
                row.interface
            },
            usage_page: if row.usage_page == ANY_VENDOR_PAGE {
                0xff72
            } else {
                row.usage_page
            },
            usage: if row.usage_page == ANY_VENDOR_PAGE {
                0x00a1
            } else {
                row.usage
            },
            path: CString::new(path).unwrap(),
            product: String::new(),
            vendor: String::new(),
        }
    }

    fn natives(selected: &[(Pick, Node)]) -> Vec<&'static str> {
        selected
            .iter()
            .filter_map(|(pick, _)| match pick {
                Pick::Native(d) => Some(d.model),
                _ => None,
            })
            .collect()
    }

    fn hidden_unless_enabled(family: fn(&Family) -> bool, expected: usize) {
        let rows = rows_of(family);
        assert_eq!(rows.len(), expected);
        let nodes = || {
            rows.iter()
                .enumerate()
                .map(|(i, row)| node_for(row, &format!("p{i}")))
                .collect::<Vec<_>>()
        };
        let off = select_in(
            &TABLES,
            nodes(),
            ScanOptions {
                experimental: false,
            },
        );
        assert!(off.is_empty(), "switch off: {:?}", natives(&off));
        let on = select_in(&TABLES, nodes(), ScanOptions { experimental: true });
        let models: Vec<&str> = rows.iter().map(|r| r.model).collect();
        assert_eq!(
            natives(&on),
            models,
            "switch on: each row picks its own device"
        );
    }

    #[test]
    fn razer_rows_hidden_unless_enabled() {
        hidden_unless_enabled(is_razer, 45);
    }

    #[test]
    fn asus_rows_hidden_unless_enabled() {
        hidden_unless_enabled(is_asus, 4);
    }

    #[test]
    fn logitech_rows_hidden_unless_enabled() {
        hidden_unless_enabled(is_logitech, 6);
    }

    #[test]
    fn experimental_rows_never_shadow_verified_rows() {
        for row in &ROWS {
            assert_eq!(row.tier, Tier::Experimental, "{}", row.model);
            for verified in &DESCRIPTORS {
                assert_eq!(verified.tier, Tier::Verified);
                assert_ne!(row.model, verified.model);
                assert_ne!(
                    (row.vid, row.pid),
                    (verified.vid, verified.pid),
                    "{} shares a device with {}",
                    row.model,
                    verified.model
                );
            }
        }
        // Verified rows never use the wildcard selectors.
        assert!(
            DESCRIPTORS
                .iter()
                .all(|d| d.interface != ANY_INTERFACE && d.usage_page != ANY_VENDOR_PAGE)
        );
        // With the switch on, verified devices are still picked by their verified row,
        // and selecting through both tables equals the verified-only selection.
        let verified_nodes = || {
            DESCRIPTORS
                .iter()
                .enumerate()
                .map(|(i, d)| node_for(d, &format!("v{i}")))
                .collect::<Vec<_>>()
        };
        for experimental in [false, true] {
            let options = ScanOptions { experimental };
            let all = select_in(&TABLES, verified_nodes(), options);
            let only = select(&DESCRIPTORS, verified_nodes(), options);
            assert_eq!(natives(&all), natives(&only));
            assert_eq!(
                natives(&all),
                vec![
                    "logitech-g560",
                    "razer-basilisk-v3",
                    "asus-rog-strix-scope-ii-nx",
                    "asus-aura-usb-19af"
                ]
            );
        }
    }

    #[test]
    fn experimental_rows_are_unique() {
        let all: Vec<&Descriptor> = DESCRIPTORS.iter().chain(ROWS.iter()).collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.model, b.model);
                assert_ne!(
                    (a.vid, a.pid, a.interface, a.usage_page, a.usage),
                    (b.vid, b.pid, b.interface, b.usage_page, b.usage)
                );
            }
        }
    }

    #[test]
    fn wildcard_rows_take_only_vendor_collections() {
        let aura = rows_of(is_asus)[0];
        let mut node = node_for(aura, "a");
        assert!(aura.selects(&node));
        node.interface = 0;
        node.usage_page = 0xff00;
        node.usage = 0x0001;
        assert!(aura.selects(&node), "any interface, any vendor page");
        for (page, usage) in [(0x0001, 0x0006), (0x000c, 0x0001), (0x0059, 0x0001)] {
            node.usage_page = page;
            node.usage = usage;
            assert!(!aura.selects(&node), "page {page:04x} is not a vendor page");
        }
        node.usage_page = 0xff72;
        node.pid = 0x19b0;
        assert!(!aura.selects(&node), "other PIDs");
        // The Logitech row without an interface still needs the HID++ long collection.
        let lightspeed = ROWS
            .iter()
            .find(|d| d.model == "logitech-g502-lightspeed")
            .unwrap();
        let mut node = node_for(lightspeed, "l");
        node.interface = 5;
        assert!(lightspeed.selects(&node));
        node.usage = 0x0001;
        assert!(!lightspeed.selects(&node), "short-report collection");
    }

    #[test]
    fn experimental_layouts_keep_points_inside_parts_and_parts_on_canvas() {
        for row in &ROWS {
            let mut protocol = row.family.build();
            let summary = protocol.assume();
            let mut device = Lighting::new(
                row,
                format!("{}#0000", row.model),
                Box::new(MockIo::new()),
                protocol,
                summary,
            );
            for lengths in [0u16, 1, 120, 300] {
                let mut settings = DeviceSettings::default();
                for part in device.info().parts.iter().filter(|p| p.adjustable) {
                    settings.strip_lengths.insert(part.key.clone(), lengths);
                }
                device.configure(&settings);
                let info = device.info();
                assert!(info.experimental, "{}", row.model);
                assert_eq!(info.kind, row.kind);
                assert!(info.led_count() > 0, "{}", row.model);
                assert!(!info.detail.contains('\\') && !info.detail.contains('#'));
                assert!(!info.detail.contains("-2147483648"), "{}", info.detail);
                for part in &info.parts {
                    assert!(!part.name.is_empty());
                    assert!(
                        part.points
                            .iter()
                            .flatten()
                            .all(|v| (0.0..=1.0).contains(v)),
                        "{}",
                        row.model
                    );
                    let home = part.home;
                    assert!((0.0..=1.0).contains(&home.x) && (0.0..=1.0).contains(&home.y));
                    assert!(part.extent.iter().all(|v| *v > 0.0 && *v <= 1.0));
                    assert!(part.spread.iter().all(|v| *v > 0.0 && *v < 0.5));
                }
                let frame = vec![[1, 2, 3]; info.led_count()];
                device.write(&frame).unwrap();
                assert!(device.write(&frame[1..]).is_err(), "wrong length refused");
            }
        }
    }

    #[test]
    fn razer_matrix_sizes_match_the_layout() {
        for row in rows_of(is_razer) {
            let Family::RazerMatrix(layout) = row.family else {
                unreachable!()
            };
            let parts = row.family.build().parts();
            assert_eq!(parts.len(), 1);
            assert_eq!(
                parts[0].points.len(),
                usize::from(layout.rows) * usize::from(layout.columns),
                "{}",
                row.model
            );
            assert!(matches!(layout.transaction, 0x1f | 0x3f | 0xff));
            assert!(matches!(layout.led, LED_ZERO | LED_BACKLIGHT));
        }
    }
}
