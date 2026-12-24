//! DXGI Desktop Duplication with GPU mip generation and compact CPU readback.
//!
//! Per new desktop image the CPU work is: queue a copy plus `GenerateMips` on the GPU,
//! release the frame, then map a staging texture of at most a few thousand pixels and
//! average it into the 32 x 18 grid. An HDR desktop goes through [`tone::Tone`] instead of
//! the copy, so every pixel is brought into the range of the lights before it is averaged
//! (docs/DECISIONS.md ADR-032).

#[cfg(test)]
mod hdr_tests;
mod tone;

use super::helper::{Failure, Fault, FrameSource, Release};
use chroma_core::Rgb;
use std::time::{Duration, Instant};
use tone::{Blocks, DEFAULT_WHITE, Tone, White};
use windows::Win32::Foundation::{E_ACCESSDENIED, HMODULE};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_UNKNOWN};
use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::*, Dxgi::*};
use windows::core::{Error, Interface};

const GRID_WIDTH: u32 = chroma_core::GRID_WIDTH as u32;
const GRID_HEIGHT: u32 = chroma_core::GRID_HEIGHT as u32;
const READBACK_TIMEOUT: Duration = Duration::from_millis(500);
const READBACK_POLL: Duration = Duration::from_millis(1);
/// Formats offered to `DuplicateOutput1`: FP16 scRGB keeps HDR desktops intact, BGRA is
/// the common SDR desktop format and must always be listed.
const FORMATS: [DXGI_FORMAT; 2] = [DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_B8G8R8A8_UNORM];

struct Output {
    adapter: IDXGIAdapter1,
    output: IDXGIOutput,
    desc: DXGI_OUTPUT_DESC,
}

/// Attached outputs, primary (desktop origin) first. Creates a fresh factory every time
/// so adapter and topology changes are picked up.
fn outputs() -> windows::core::Result<Vec<Output>> {
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
    let mut outputs = Vec::new();
    for adapter_index in 0.. {
        let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(error),
        };
        for output_index in 0.. {
            let output = match unsafe { adapter.EnumOutputs(output_index) } {
                Ok(output) => output,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => return Err(error),
            };
            let desc = unsafe { output.GetDesc()? };
            if desc.AttachedToDesktop.as_bool() {
                outputs.push(Output {
                    adapter: adapter.clone(),
                    output,
                    desc,
                });
            }
        }
    }
    outputs.sort_by_key(|output| {
        let rect = output.desc.DesktopCoordinates;
        (!(rect.left == 0 && rect.top == 0), rect.left, rect.top)
    });
    Ok(outputs)
}

pub fn displays() -> Vec<String> {
    outputs()
        .unwrap_or_default()
        .into_iter()
        .map(|output| {
            let name = String::from_utf16_lossy(&output.desc.DeviceName);
            let rect = output.desc.DesktopCoordinates;
            format!(
                "{} · {} × {}",
                name.trim_end_matches('\0'),
                rect.right - rect.left,
                rect.bottom - rect.top,
            )
        })
        .collect()
}

/// Maps an HRESULT to the recovery class the helper loop acts on.
fn classify(operation: &str, error: &Error) -> Failure {
    let code = error.code();
    let fault = if code == DXGI_ERROR_ACCESS_LOST {
        Fault::AccessLost
    } else if code == E_ACCESSDENIED || code == DXGI_ERROR_SESSION_DISCONNECTED {
        Fault::AccessDenied
    } else if code == DXGI_ERROR_UNSUPPORTED {
        Fault::Unsupported
    } else if code == DXGI_ERROR_NOT_CURRENTLY_AVAILABLE {
        Fault::NotAvailable
    } else if [
        DXGI_ERROR_DEVICE_REMOVED,
        DXGI_ERROR_DEVICE_RESET,
        DXGI_ERROR_DEVICE_HUNG,
        DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    ]
    .contains(&code)
    {
        Fault::DeviceLost
    } else {
        Fault::Other
    };
    Failure::new(fault, format!("{operation}: {error}"))
}

/// The DXGI implementation of [`FrameSource`].
#[derive(Default)]
pub struct Dxgi {
    // Field order is drop order: the duplication goes before the device it was made on.
    duplication: Option<Duplication>,
    gpu: Option<Gpu>,
}

struct Duplication {
    duplication: IDXGIOutputDuplication,
    rotation: DXGI_MODE_ROTATION,
    white: White,
}

struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// Adapter the device was created on, as (LowPart, HighPart).
    luid: (u32, i32),
    /// Made when the first HDR desktop arrives.
    tone: Option<Tone>,
    /// The shader pass failed on this device: average linear light instead.
    tone_failed: bool,
    textures: Option<Textures>,
}

impl Drop for Gpu {
    fn drop(&mut self) {
        self.textures = None;
        // D3D11 defers destroying released resources until the context flushes. Clearing
        // and flushing here returns their memory before a replacement device is created,
        // so repeated recreations cannot stack up GPU memory.
        unsafe {
            self.context.ClearState();
            self.context.Flush();
        }
    }
}

impl FrameSource for Dxgi {
    fn open(&mut self, display: usize) -> Result<(), Failure> {
        self.duplication = None;
        let output = outputs()
            .map_err(|error| classify("Enumerating displays", &error))?
            .into_iter()
            .nth(display)
            .ok_or_else(|| {
                Failure::new(
                    Fault::OutputGone,
                    format!("Display {} is not connected", display + 1),
                )
            })?;
        let luid = unsafe { output.adapter.GetDesc1() }
            .map(|desc| (desc.AdapterLuid.LowPart, desc.AdapterLuid.HighPart))
            .map_err(|error| classify("Reading the display adapter", &error))?;
        if self.gpu.as_ref().is_some_and(|gpu| gpu.luid != luid) {
            self.gpu = None;
        }
        let gpu = match self.gpu.take() {
            Some(gpu) => gpu,
            None => Gpu::new(&output.adapter, luid)?,
        };
        let gpu = self.gpu.insert(gpu);
        let duplication = duplicate(&output.output, &gpu.device)?;
        let rotation = unsafe { duplication.GetDesc().Rotation };
        self.duplication = Some(Duplication {
            duplication,
            rotation,
            white: White::new(output.desc.DeviceName),
        });
        Ok(())
    }

    fn next(&mut self, timeout: Duration, cells: &mut [Rgb]) -> Result<bool, Failure> {
        let (Some(duplication), Some(gpu)) = (self.duplication.as_mut(), self.gpu.as_mut()) else {
            return Err(Failure::new(
                Fault::Other,
                "Capture used before it was opened",
            ));
        };
        let timeout_ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        match unsafe {
            duplication
                .duplication
                .AcquireNextFrame(timeout_ms, &mut info, &mut resource)
        } {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(false),
            Err(error) => return Err(classify("Acquiring the desktop frame", &error)),
        }
        // LastPresentTime 0 means no new desktop image: a pointer-only update, or the
        // first frame of a new duplication, whose surface is still black (measured live).
        // DWM presents the real image a few ms later.
        let queued = if info.LastPresentTime == 0 {
            drop(resource);
            Ok(false)
        } else {
            let white = &mut duplication.white;
            texture_of(resource)
                .and_then(|source| gpu.queue(&source, duplication.rotation, || white.level()))
                .map(|()| true)
        };
        // The copy is queued (and flushed); hand the image back to DWM right away.
        let released = unsafe { duplication.duplication.ReleaseFrame() }
            .map_err(|error| classify("Releasing the desktop frame", &error));
        let queued = queued?;
        released?;
        if !queued {
            return Ok(false);
        }
        gpu.read(cells, duplication.rotation)?;
        Ok(true)
    }

    fn release(&mut self, level: Release) {
        self.duplication = None;
        if level == Release::Device {
            self.gpu = None;
        }
    }
}

/// Starts duplicating `output`, preferring `DuplicateOutput1` so an HDR desktop arrives as
/// FP16 scRGB; plain `DuplicateOutput` always converts to 8-bit BGRA.
fn duplicate(
    output: &IDXGIOutput,
    device: &ID3D11Device,
) -> Result<IDXGIOutputDuplication, Failure> {
    if let Ok(output5) = output.cast::<IDXGIOutput5>() {
        match unsafe { output5.DuplicateOutput1(device, 0, &FORMATS) } {
            Ok(duplication) => return Ok(duplication),
            Err(error) => {
                let failure = classify("Opening desktop duplication", &error);
                // The fallback cannot change these; report them as they are.
                if matches!(
                    failure.fault,
                    Fault::AccessDenied
                        | Fault::NotAvailable
                        | Fault::DeviceLost
                        | Fault::AccessLost
                ) {
                    return Err(failure);
                }
            }
        }
    }
    let output1: IDXGIOutput1 = output
        .cast()
        .map_err(|error| classify("Opening the display output", &error))?;
    unsafe { output1.DuplicateOutput(device) }
        .map_err(|error| classify("Opening desktop duplication", &error))
}

fn texture_of(frame: Option<IDXGIResource>) -> Result<ID3D11Texture2D, Failure> {
    frame
        .ok_or_else(|| Failure::new(Fault::Other, "DXGI returned no desktop texture"))?
        .cast()
        .map_err(|error| classify("Reading the desktop texture", &error))
}

impl Gpu {
    fn new(adapter: &IDXGIAdapter1, luid: (u32, i32)) -> Result<Self, Failure> {
        Self::create(Some(adapter), D3D_DRIVER_TYPE_UNKNOWN, luid)
    }

    fn create(
        adapter: Option<&IDXGIAdapter>,
        driver: D3D_DRIVER_TYPE,
        luid: (u32, i32),
    ) -> Result<Self, Failure> {
        let mut device = None;
        let mut context = None;
        unsafe {
            D3D11CreateDevice(
                adapter,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(|error| classify("Creating the capture device", &error))?;
        let device =
            device.ok_or_else(|| Failure::new(Fault::Other, "D3D11 returned no device"))?;
        let context =
            context.ok_or_else(|| Failure::new(Fault::Other, "D3D11 returned no context"))?;
        Ok(Self {
            device,
            context,
            luid,
            tone: None,
            tone_failed: false,
            textures: None,
        })
    }

    /// Queues desktop copy (or tone mapping), mip generation and staging copy, then
    /// flushes. `white` gives the SDR white level and is only asked for an HDR desktop.
    fn queue(
        &mut self,
        source: &ID3D11Texture2D,
        rotation: DXGI_MODE_ROTATION,
        white: impl FnOnce() -> f32,
    ) -> Result<(), Failure> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { source.GetDesc(&mut desc) };
        if self.textures.as_ref().is_none_or(|textures| {
            (
                textures.width,
                textures.height,
                textures.format,
                textures.bind,
            ) != (desc.Width, desc.Height, desc.Format, desc.BindFlags)
        }) {
            // Old textures go first so a format switch (HDR toggle) never holds both sets.
            self.textures = None;
            let hdr = desc.Format == DXGI_FORMAT_R16G16B16A16_FLOAT;
            if hdr && self.tone.is_none() && !self.tone_failed {
                self.tone = Tone::new(&self.device);
                self.tone_failed = self.tone.is_none();
            }
            let tone = self.tone.is_some();
            let textures = Textures::new(&self.device, desc, rotation, tone);
            self.textures = Some(textures.map_err(|failure| self.without_tone(failure))?);
        }
        let Some(textures) = self.textures.as_mut() else {
            return Err(Failure::new(Fault::Other, "Missing capture textures"));
        };
        if let Encoding::ScRgb(level) = &mut textures.encoding {
            *level = white();
        } else if let (Some(blocks), Some(tone)) = (&textures.blocks, &self.tone) {
            let drawn = tone.draw(&self.device, &self.context, source, blocks, white());
            if let Err(failure) = drawn {
                return Err(self.without_tone(failure));
            }
        }
        unsafe {
            if let Some((mips, view)) = &textures.mips {
                if textures.blocks.is_none() {
                    self.context
                        .CopySubresourceRegion(mips, 0, 0, 0, 0, source, 0, None);
                }
                self.context.GenerateMips(view);
                self.context.CopySubresourceRegion(
                    &textures.staging,
                    0,
                    0,
                    0,
                    0,
                    mips,
                    textures.level,
                    None,
                );
            } else {
                self.context
                    .CopySubresourceRegion(&textures.staging, 0, 0, 0, 0, source, 0, None);
            }
            // A DO_NOT_WAIT Map has no implicit flush; submit the work now.
            self.context.Flush();
            self.device.GetDeviceRemovedReason()
        }
        .map_err(|error| classify("Submitting capture downscale", &error))
    }

    /// After a failure that is about the shader pass and not the device, the next attempt
    /// goes without it.
    fn without_tone(&mut self, failure: Failure) -> Failure {
        if self.tone.is_some() && matches!(failure.fault, Fault::Other | Fault::Unsupported) {
            self.tone = None;
            self.tone_failed = true;
            self.textures = None;
        }
        failure
    }

    /// Waits (polling, bounded) for the staging copy and averages it into `cells`.
    fn read(&mut self, cells: &mut [Rgb], rotation: DXGI_MODE_ROTATION) -> Result<(), Failure> {
        let Some(textures) = self.textures.as_ref() else {
            return Err(Failure::new(Fault::Other, "Missing capture textures"));
        };
        let started = Instant::now();
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        loop {
            match unsafe {
                self.context.Map(
                    &textures.staging,
                    0,
                    D3D11_MAP_READ,
                    D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                    Some(&mut map),
                )
            } {
                Ok(()) => break,
                Err(error) if error.code() == DXGI_ERROR_WAS_STILL_DRAWING => {
                    if started.elapsed() >= READBACK_TIMEOUT {
                        return Err(Failure::new(
                            Fault::ReadbackTimeout,
                            "Desktop capture GPU readback timed out",
                        ));
                    }
                    std::thread::sleep(READBACK_POLL);
                }
                Err(error) => return Err(classify("Reading the desktop sample", &error)),
            }
        }
        let stride = map.RowPitch as usize;
        let byte_count = stride * (textures.sample_height as usize - 1)
            + textures.sample_width as usize * textures.encoding.bytes_per_pixel();
        // The mapping stays valid until Unmap below. RowPitch may include driver padding.
        let data = unsafe { std::slice::from_raw_parts(map.pData.cast::<u8>(), byte_count) };
        area_grid_into(
            data,
            stride,
            textures.sample_width,
            textures.sample_height,
            rotation,
            textures.encoding,
            cells,
        );
        unsafe { self.context.Unmap(&textures.staging, 0) };
        Ok(())
    }
}

struct Textures {
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    /// How the driver hands the desktop image out (`D3D11_BIND_FLAG`).
    bind: u32,
    encoding: Encoding,
    sample_width: u32,
    sample_height: u32,
    /// Level of `mips` that is read back.
    level: u32,
    mips: Option<(ID3D11Texture2D, ID3D11ShaderResourceView)>,
    /// Set when [`Tone`] draws level 0 of `mips` instead of a copy of the desktop.
    blocks: Option<Blocks>,
    staging: ID3D11Texture2D,
}

impl Textures {
    fn new(
        device: &ID3D11Device,
        source: D3D11_TEXTURE2D_DESC,
        rotation: DXGI_MODE_ROTATION,
        tone: bool,
    ) -> Result<Self, Failure> {
        let encoding = match source.Format {
            DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8X8_UNORM => Encoding::Bgra,
            DXGI_FORMAT_R8G8B8A8_UNORM => Encoding::Rgba,
            DXGI_FORMAT_R16G16B16A16_FLOAT if tone => Encoding::Mapped,
            DXGI_FORMAT_R16G16B16A16_FLOAT => Encoding::ScRgb(DEFAULT_WHITE),
            format => {
                return Err(Failure::new(
                    Fault::Unsupported,
                    format!("Unexpected desktop texture format {format:?}"),
                ));
            }
        };
        if source.Width == 0 || source.Height == 0 {
            return Err(Failure::new(
                Fault::Unsupported,
                "Desktop texture has zero area",
            ));
        }
        let (width, height) = (source.Width, source.Height);
        let level = mip_level(width, height, rotation);
        let sample_width = width >> level;
        let sample_height = height >> level;
        let mapped = matches!(encoding, Encoding::Mapped);
        // The shader does the first levels itself.
        let drawn = if mapped { level.min(tone::LEVELS) } else { 0 };
        let level = level - drawn;
        let mips = if level > 0 || mapped {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: width >> drawn,
                Height: height >> drawn,
                MipLevels: level + 1,
                BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32,
                CPUAccessFlags: 0,
                Usage: D3D11_USAGE_DEFAULT,
                ..source
            };
            let texture = create_texture(device, &desc)?;
            let mut view = None;
            unsafe { device.CreateShaderResourceView(&texture, None, Some(&mut view)) }
                .map_err(|error| classify("Creating the mip view", &error))?;
            let view =
                view.ok_or_else(|| Failure::new(Fault::Other, "D3D11 returned no mip view"))?;
            Some((texture, view))
        } else {
            None
        };
        let blocks = match &mips {
            Some((texture, _)) if mapped => Some(Blocks::new(device, texture, &source, drawn)?),
            _ => None,
        };
        let staging_desc = D3D11_TEXTURE2D_DESC {
            Width: sample_width,
            Height: sample_height,
            MipLevels: 1,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..source
        };
        let staging = create_texture(device, &staging_desc)?;
        Ok(Self {
            width,
            height,
            format: source.Format,
            bind: source.BindFlags,
            encoding,
            sample_width,
            sample_height,
            level,
            mips,
            blocks,
            staging,
        })
    }
}

fn create_texture(
    device: &ID3D11Device,
    desc: &D3D11_TEXTURE2D_DESC,
) -> Result<ID3D11Texture2D, Failure> {
    let mut texture = None;
    unsafe { device.CreateTexture2D(desc, None, Some(&mut texture)) }
        .map_err(|error| classify("Creating the desktop sample texture", &error))?;
    texture.ok_or_else(|| Failure::new(Fault::Other, "D3D11 returned no desktop sample texture"))
}

fn quarter_turn(rotation: DXGI_MODE_ROTATION) -> bool {
    matches!(
        rotation,
        DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270
    )
}

fn mip_level(width: u32, height: u32, rotation: DXGI_MODE_ROTATION) -> u32 {
    let (grid_x, grid_y) = if quarter_turn(rotation) {
        (GRID_HEIGHT, GRID_WIDTH)
    } else {
        (GRID_WIDTH, GRID_HEIGHT)
    };
    (width / grid_x).min(height / grid_y).max(1).ilog2()
}

#[derive(Clone, Copy)]
enum Encoding {
    Bgra,
    Rgba,
    /// sRGB from [`Tone`], 0 to 1 in FP16.
    Mapped,
    /// Linear light and the SDR white level; only when the shader cannot run.
    ScRgb(f32),
}

impl Encoding {
    fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Bgra | Self::Rgba => 4,
            Self::Mapped | Self::ScRgb(_) => 8,
        }
    }

    fn rgb(self, data: &[u8]) -> [f32; 3] {
        match self {
            Self::Bgra => [data[2], data[1], data[0]].map(f32::from),
            Self::Rgba => [data[0], data[1], data[2]].map(f32::from),
            Self::Mapped | Self::ScRgb(_) => [0, 2, 4].map(|index| {
                let value = half_to_float(u16::from_le_bytes([data[index], data[index + 1]]));
                if value.is_finite() { value } else { 0.0 }
            }),
        }
    }

    fn encode(self, rgb: [f32; 3]) -> [u8; 3] {
        match self {
            Self::Bgra | Self::Rgba => rgb.map(|component| component.round() as u8),
            Self::Mapped => rgb.map(|component| (component * 255.0).round() as u8),
            Self::ScRgb(white) => {
                // Scale the whole color when it exceeds SDR white to preserve its RGB
                // channel ratios.
                let peak = rgb.into_iter().fold(white, f32::max);
                rgb.map(|component| {
                    let linear = (component / peak).clamp(0.0, 1.0);
                    let srgb = if linear <= 0.0031308 {
                        linear * 12.92
                    } else {
                        1.055 * linear.powf(1.0 / 2.4) - 0.055
                    };
                    (srgb * 255.0).round() as u8
                })
            }
        }
    }
}

fn half_to_float(bits: u16) -> f32 {
    let sign = u32::from(bits & 0x8000) << 16;
    let exponent = u32::from((bits >> 10) & 0x1f);
    let fraction = u32::from(bits & 0x03ff);
    match exponent {
        0 => f32::from_bits(sign | (103 << 23)) * fraction as f32,
        31 => f32::from_bits(sign | 0x7f80_0000 | fraction << 13),
        _ => f32::from_bits(sign | ((exponent + 112) << 23) | fraction << 13),
    }
}

/// Area-weighted average of the sampled (rotated) image into `out`, row-major
/// `GRID_WIDTH x GRID_HEIGHT`. Writes in place so the helper allocates nothing per frame.
fn area_grid_into(
    data: &[u8],
    stride: usize,
    width: u32,
    height: u32,
    rotation: DXGI_MODE_ROTATION,
    encoding: Encoding,
    out: &mut [Rgb],
) {
    let (columns, rows) = if quarter_turn(rotation) {
        (height, width)
    } else {
        (width, height)
    };
    let mut cells = out.iter_mut();
    for grid_y in 0..GRID_HEIGHT {
        let top = grid_y * rows;
        let bottom = (grid_y + 1) * rows;
        for grid_x in 0..GRID_WIDTH {
            let left = grid_x * columns;
            let right = (grid_x + 1) * columns;
            let mut rgb = [0.0f32; 3];
            for y in top / GRID_HEIGHT..bottom.div_ceil(GRID_HEIGHT) {
                let wy = bottom.min((y + 1) * GRID_HEIGHT) - top.max(y * GRID_HEIGHT);
                for x in left / GRID_WIDTH..right.div_ceil(GRID_WIDTH) {
                    let wx = right.min((x + 1) * GRID_WIDTH) - left.max(x * GRID_WIDTH);
                    let (sx, sy) = match rotation {
                        DXGI_MODE_ROTATION_ROTATE90 => (y, height - 1 - x),
                        DXGI_MODE_ROTATION_ROTATE180 => (width - 1 - x, height - 1 - y),
                        DXGI_MODE_ROTATION_ROTATE270 => (width - 1 - y, x),
                        _ => (x, y),
                    };
                    let offset = sy as usize * stride + sx as usize * encoding.bytes_per_pixel();
                    let weight = (wx * wy) as f32;
                    for (sum, component) in rgb.iter_mut().zip(encoding.rgb(&data[offset..])) {
                        *sum += component * weight;
                    }
                }
            }
            let area = (columns * rows) as f32;
            if let Some(cell) = cells.next() {
                *cell = encoding.encode(rgb.map(|channel| channel / area));
            }
        }
    }
}

#[cfg(test)]
fn area_grid(
    data: &[u8],
    stride: usize,
    width: u32,
    height: u32,
    rotation: DXGI_MODE_ROTATION,
    encoding: Encoding,
) -> Vec<Rgb> {
    let mut grid = vec![[0; 3]; (GRID_WIDTH * GRID_HEIGHT) as usize];
    area_grid_into(data, stride, width, height, rotation, encoding, &mut grid);
    grid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn correct_rotation_and_bgra_order_with_padded_rows() {
        // BGRA red/green; blue/white, with a padded pixel per row.
        let data = [
            0, 0, 255, 0, 0, 255, 0, 0, 42, 42, 42, 42, 255, 0, 0, 0, 255, 255, 255, 0, 42, 42, 42,
            42,
        ];
        for (rotation, first, last) in [
            (DXGI_MODE_ROTATION_IDENTITY, [255, 0, 0], [255, 255, 255]),
            (DXGI_MODE_ROTATION_ROTATE90, [0, 0, 255], [0, 255, 0]),
            (DXGI_MODE_ROTATION_ROTATE180, [255, 255, 255], [255, 0, 0]),
            (DXGI_MODE_ROTATION_ROTATE270, [0, 255, 0], [0, 0, 255]),
        ] {
            let grid = area_grid(&data, 12, 2, 2, rotation, Encoding::Bgra);
            assert_eq!(grid.len(), 576);
            assert_eq!(grid[0], first);
            assert_eq!(grid[575], last);
        }
    }

    #[test]
    fn fractional_overlap_preserves_edge_samples() {
        let mut data = [0; 33 * 4];
        for pixel in [0, 32] {
            data[pixel * 4 + 2] = 255;
        }
        let grid = area_grid(
            &data,
            33 * 4,
            33,
            1,
            DXGI_MODE_ROTATION_IDENTITY,
            Encoding::Bgra,
        );
        assert_eq!(grid[0], [247, 0, 0]);
        assert_eq!(grid[31], [247, 0, 0]);
        assert_eq!(grid[1], [0, 0, 0]);
    }

    #[test]
    fn fp16_desktop_tone_maps_with_color_ratios_and_subnormals_intact() {
        assert_eq!(half_to_float(0x0001), 2.0f32.powi(-24));
        assert_eq!(half_to_float(0xbc00), -1.0);
        let data = [0x00, 0x44, 0x00, 0x40, 0x00, 0x3c, 0x00, 0x3c];
        let grid = area_grid(
            &data,
            8,
            1,
            1,
            DXGI_MODE_ROTATION_IDENTITY,
            Encoding::ScRgb(2.0),
        );
        assert!(grid.into_iter().all(|pixel| pixel == [255, 188, 137]));
    }

    #[test]
    fn mip_keeps_enough_cells_for_landscape_and_portrait() {
        let identity = DXGI_MODE_ROTATION_IDENTITY;
        assert_eq!(mip_level(3840, 2160, identity), 6);
        assert_eq!(mip_level(1080, 1920, DXGI_MODE_ROTATION_ROTATE90), 5);
        assert_eq!(mip_level(31, 17, identity), 0);
    }
}
