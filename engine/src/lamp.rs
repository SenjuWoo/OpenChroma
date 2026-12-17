// Opt-in LampArray backend (ADR-001): kept compiling under `--features lamparray`, but
// not wired into the runtime until OpenChroma ships with package identity.
#![allow(dead_code)]
use std::{
    sync::{
        OnceLock,
        mpsc::{self, RecvTimeoutError},
    },
    time::Duration,
};

use windows::{
    Devices::{Enumeration::DeviceInformation, Lights::LampArray},
    UI::Color,
    Win32::System::Com::CoIncrementMTAUsage,
    core::HSTRING,
};

const OPERATION_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_LAMPS: i32 = 4096;

// windows-rs caches WinRT activation factories per process. Tearing an apartment
// down invalidates those cached pointers, so the MTA is pinned for the process
// lifetime and never uninitialized (a later activation would otherwise crash).
#[derive(Clone, Copy)]
struct Apartment;

impl Apartment {
    fn enter() -> Result<Self, String> {
        static MTA: OnceLock<Result<(), String>> = OnceLock::new();
        MTA.get_or_init(|| {
            unsafe { CoIncrementMTAUsage() }
                .map(std::mem::forget)
                .map_err(|error| format!("Windows lighting needs the COM MTA: {error}"))
        })
        .clone()
        .map(|()| Self)
    }
}

#[derive(Clone)]
pub struct Endpoint {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub alias: Option<String>,
    path: HSTRING,
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("detail", &self.detail)
            .field("alias", &self.alias)
            .finish_non_exhaustive()
    }
}

fn device_key(path: &str, name: &str) -> (String, Option<String>) {
    let path = path.to_ascii_lowercase();
    // FNV-1a gives a stable ID for the Windows device interface across processes.
    let hash = path.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    let contains_ids = |pattern: &str| {
        path.match_indices(pattern).any(|(offset, prefix)| {
            let suffix = &path[offset + prefix.len()..];
            !suffix.as_bytes().first().is_some_and(u8::is_ascii_hexdigit)
        })
    };
    let alias = [
        ("vid_046d&pid_0a78", "g560"),
        ("vid_1532&pid_0099", "basilisk"),
        ("vid_0b05&pid_1ab3", "scope"),
        ("vid_0b05&pid_19af", "aura"),
        ("vid_0b05&pid_1cbc", "monitor"),
    ]
    .into_iter()
    .find_map(|(pattern, alias)| contains_ids(pattern).then_some(alias))
    .or_else(|| {
        // The G560 installed on Windows can be exposed through a software
        // interface whose path does not include the physical USB identifiers.
        [
            "G560",
            "Logitech G560 Gaming Speaker",
            "Logitech G560 Gaming Speakers",
        ]
        .iter()
        .any(|model| model.eq_ignore_ascii_case(name.trim()))
        .then_some("g560")
    });
    (format!("lamp-{hash:016x}"), alias.map(str::to_owned))
}

// Listen for WinRT completion on an MTA callback and cancel on timeout. The
// queue can hold the one result even when completion runs before registration returns.
macro_rules! wait_for {
    ($operation:expr, $label:literal) => {{
        let operation = $operation.map_err(|error| format!("{}: {error}", $label))?;
        let (sender, receiver) = mpsc::sync_channel(1);
        operation
            .when(move |result| {
                let _ = sender.send(result);
            })
            .map_err(|error| format!("{}: {error}", $label))?;
        match receiver.recv_timeout(OPERATION_TIMEOUT) {
            Ok(result) => {
                let _ = operation.Close();
                result.map_err(|error| format!("{}: {error}", $label))
            }
            Err(RecvTimeoutError::Timeout) => {
                let _ = operation.Cancel();
                Err(format!("{} timed out", $label))
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = operation.Cancel();
                Err(format!("{} lost its completion callback", $label))
            }
        }
    }};
}

pub fn scan() -> Result<Vec<Endpoint>, String> {
    let _apartment = Apartment::enter()?;
    let selector = LampArray::GetDeviceSelector()
        .map_err(|error| format!("Windows Dynamic Lighting selector: {error}"))?;
    let devices = wait_for!(
        DeviceInformation::FindAllAsyncAqsFilter(&selector),
        "Windows Dynamic Lighting discovery"
    )?;
    let count = devices.Size().map_err(|error| error.to_string())?;
    let mut endpoints = Vec::with_capacity(count as usize);
    for index in 0..count {
        let dev = devices.GetAt(index).map_err(|error| error.to_string())?;
        let path = dev.Id().map_err(|error| error.to_string())?;
        let name = dev.Name().unwrap_or_default().to_string_lossy();
        let (id, alias) = device_key(&path.to_string_lossy(), &name);
        endpoints.push(Endpoint {
            id,
            name: if name.trim().is_empty() {
                "Windows lighting device".to_owned()
            } else {
                name
            },
            detail: "Windows Dynamic Lighting · LampArray".to_owned(),
            alias,
            path,
        });
    }
    endpoints.sort_unstable_by(|a, b| a.id.cmp(&b.id));
    endpoints.dedup_by(|a, b| a.id == b.id);
    Ok(endpoints)
}

fn axis(position: f32, length: f32) -> f32 {
    if position.is_finite() && length.is_finite() && length > 0.0 {
        (position / length).clamp(0.0, 1.0)
    } else {
        0.5
    }
}

fn ensure_available(array: &LampArray) -> Result<(), String> {
    if !array.IsConnected().map_err(|error| error.to_string())? {
        return Err("Windows lighting device disconnected".to_owned());
    }
    if !array.IsAvailable().map_err(|error| error.to_string())? {
        return Err("Windows has not assigned control to OpenChroma. Check Settings > Personalization > Dynamic lighting. Background control requires Windows app identity.".to_owned());
    }
    Ok(())
}

impl Endpoint {
    pub fn open(&self) -> Result<Output, String> {
        let apartment = Apartment::enter()?;
        let array = wait_for!(
            LampArray::FromIdAsync(&self.path),
            "Open Windows Dynamic Lighting device"
        )?;
        ensure_available(&array)?;
        let count = array.LampCount().map_err(|error| error.to_string())?;
        if !(1..=MAX_LAMPS).contains(&count) {
            return Err(format!("Unsupported Windows lighting lamp count: {count}"));
        }
        let extents = array.BoundingBox().map_err(|error| error.to_string())?;
        let mut points = Vec::with_capacity(count as usize);
        for index in 0..count {
            let position = array
                .GetLampInfo(index)
                .and_then(|info| info.Position())
                .map_err(|error| format!("Read Windows lamp position {index}: {error}"))?;
            points.push([axis(position.X, extents.X), axis(position.Y, extents.Y)]);
        }
        let ticks = array
            .MinUpdateInterval()
            .map_err(|error| error.to_string())?
            .Duration;
        let minimum_interval = Duration::from_nanos((ticks.max(0) as u64).saturating_mul(100));
        Ok(Output {
            array,
            indices: (0..count).collect(),
            points,
            colors: vec![Color::default(); count as usize],
            minimum_interval,
            _apartment: apartment,
        })
    }
}

pub struct Output {
    array: LampArray,
    indices: Vec<i32>,
    points: Vec<[f32; 2]>,
    colors: Vec<Color>,
    minimum_interval: Duration,
    _apartment: Apartment,
}

impl Output {
    pub fn points(&self) -> Vec<[f32; 2]> {
        self.points.clone()
    }

    pub fn minimum_interval(&self) -> Duration {
        self.minimum_interval
    }

    pub fn send(&mut self, colors: &[[u8; 3]]) -> Result<(), String> {
        if colors.len() != self.indices.len() {
            return Err(format!(
                "Expected {} Windows lamp colors, got {}",
                self.indices.len(),
                colors.len()
            ));
        }
        ensure_available(&self.array)?;
        for (out, &[red, green, blue]) in self.colors.iter_mut().zip(colors) {
            *out = Color {
                A: 255,
                R: red,
                G: green,
                B: blue,
            };
        }
        self.array
            .SetColorsForIndices(&self.colors, &self.indices)
            .map_err(|error| format!("Update Windows lamp colors: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::{axis, device_key};

    #[test]
    #[ignore = "reads devices and control availability in the interactive Windows session"]
    fn inspect_live_lighting_devices() {
        let endpoints = super::scan().expect("Windows lighting enumeration failed");
        eprintln!("Windows lighting endpoints: {}", endpoints.len());
        for endpoint in endpoints {
            let status = endpoint.open().map(|output| {
                format!(
                    "{} lamps, minimum interval {:?}",
                    output.points().len(),
                    output.minimum_interval()
                )
            });
            eprintln!("{} ({:?}): {status:?}", endpoint.name, endpoint.alias);
        }
    }

    #[test]
    fn device_ids_are_stable_and_aliases_use_exact_usb_ids() {
        let sample = r"\\?\HID#VID_046D&PID_0A78&MI_02#sample";
        let (id, alias) = device_key(sample, "");
        assert_eq!(alias.as_deref(), Some("g560"));
        assert_eq!(id, device_key(&sample.to_ascii_lowercase(), "").0);
        assert_ne!(id, device_key(&sample.replace("sample", "other"), "").0);
        assert!(device_key(&sample.replace("0A78", "0A781"), "").1.is_none());
        assert_eq!(
            device_key("software-device", "G560").1.as_deref(),
            Some("g560")
        );
        assert!(device_key("software-device", "My G560").1.is_none());
        assert!(id.starts_with("lamp-"));
        assert_eq!(id.len(), 21);
    }

    #[test]
    fn coordinates_fit_canvas_and_degenerate_axes_center() {
        assert_eq!(axis(1.0, 4.0), 0.25);
        assert_eq!(axis(-1.0, 4.0), 0.0);
        assert_eq!(axis(5.0, 4.0), 1.0);
        assert_eq!(axis(0.0, 0.0), 0.5);
        assert_eq!(axis(f32::NAN, 4.0), 0.5);
    }
}
