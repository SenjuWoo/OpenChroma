//! The shader pass that turns an HDR desktop into sRGB pixel by pixel while averaging it
//! (docs/DECISIONS.md ADR-032), and the SDR white level it needs.

use super::{Failure, Fault, classify, create_texture};
use std::time::{Duration, Instant};
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D::D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;

/// Levels the shader averages itself (blocks of 8 x 8 pixels); mip levels do the rest.
pub const LEVELS: u32 = 3;
/// SDR white of an HDR desktop when Windows does not tell, in scRGB units of 80 nits.
pub const DEFAULT_WHITE: f32 = 2.5;
/// How often the SDR brightness slider is looked at while pictures arrive.
const WHITE_CHECK: Duration = Duration::from_secs(3);

/// The SDR white level of one display.
pub struct White {
    /// GDI name of the display.
    name: [u16; 32],
    level: f32,
    checked: Option<Instant>,
}

impl White {
    pub fn new(name: [u16; 32]) -> Self {
        Self {
            name,
            level: DEFAULT_WHITE,
            checked: None,
        }
    }

    /// In scRGB units (1.0 = 80 nits), read again every [`WHITE_CHECK`].
    pub fn level(&mut self) -> f32 {
        let now = Instant::now();
        if self
            .checked
            .is_none_or(|at| now.duration_since(at) >= WHITE_CHECK)
        {
            self.checked = Some(now);
            self.level = sdr_white(&self.name).unwrap_or(self.level);
        }
        self.level
    }
}

/// What the "SDR content brightness" slider of the display called `name` is set to.
/// `None` when Windows does not tell.
fn sdr_white(name: &[u16; 32]) -> Option<f32> {
    let (mut paths, mut modes) = (0, 0);
    unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut paths, &mut modes) }
        .ok()
        .ok()?;
    let mut path = vec![DISPLAYCONFIG_PATH_INFO::default(); paths as usize];
    let mut mode = vec![DISPLAYCONFIG_MODE_INFO::default(); modes as usize];
    unsafe {
        QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut paths,
            path.as_mut_ptr(),
            &mut modes,
            mode.as_mut_ptr(),
            None,
        )
    }
    .ok()
    .ok()?;
    let header = |kind, size: usize, adapter: LUID, id| DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: size as u32,
        adapterId: adapter,
        id,
    };
    path.iter().take(paths as usize).find_map(|path| {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(),
                path.sourceInfo.adapterId,
                path.sourceInfo.id,
            ),
            ..Default::default()
        };
        if unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } != 0
            || source.viewGdiDeviceName != *name
        {
            return None;
        }
        let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
            header: header(
                DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                size_of::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(),
                path.targetInfo.adapterId,
                path.targetInfo.id,
            ),
            ..Default::default()
        };
        let known = unsafe { DisplayConfigGetDeviceInfo(&mut white.header) } == 0;
        (known && white.SDRWhiteLevel > 0)
            .then(|| (white.SDRWhiteLevel as f32 / 1000.0).clamp(1.0, 12.5))
    })
}

/// The target of the pass: level 0 of the mip texture.
pub struct Blocks {
    view: ID3D11RenderTargetView,
    source: [u32; 2],
    target: [u32; 2],
    /// Copy of the desktop for drivers that hand it out without shader access.
    copy: Option<ID3D11Texture2D>,
}

impl Blocks {
    /// `texture` is `source` shrunk by `drawn` levels.
    pub fn new(
        device: &ID3D11Device,
        texture: &ID3D11Texture2D,
        source: &D3D11_TEXTURE2D_DESC,
        drawn: u32,
    ) -> Result<Self, Failure> {
        let mut view = None;
        unsafe { device.CreateRenderTargetView(texture, None, Some(&mut view)) }
            .map_err(|error| classify("Creating the tone map target", &error))?;
        let view = view.ok_or_else(|| Failure::new(Fault::Other, "D3D11 returned no target"))?;
        let copy = if source.BindFlags & D3D11_BIND_SHADER_RESOURCE.0 as u32 == 0 {
            let desc = D3D11_TEXTURE2D_DESC {
                MipLevels: 1,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                MiscFlags: 0,
                CPUAccessFlags: 0,
                Usage: D3D11_USAGE_DEFAULT,
                ..*source
            };
            Some(create_texture(device, &desc)?)
        } else {
            None
        };
        Ok(Self {
            view,
            source: [source.Width, source.Height],
            target: [source.Width >> drawn, source.Height >> drawn],
            copy,
        })
    }
}

/// Layout of `Params` in `tone.hlsl`.
#[repr(C)]
struct Params {
    source: [u32; 2],
    target: [u32; 2],
    scale: f32,
    unused: [f32; 3],
}

pub struct Tone {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    params: ID3D11Buffer,
}

impl Tone {
    /// `None` when the device cannot run it; the caller then averages linear light.
    pub fn new(device: &ID3D11Device) -> Option<Self> {
        let (mut vertex, mut pixel, mut params) = (None, None, None);
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<Params>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        unsafe {
            device
                .CreateVertexShader(include_bytes!("tone_vs.cso"), None, Some(&mut vertex))
                .ok()?;
            device
                .CreatePixelShader(include_bytes!("tone_ps.cso"), None, Some(&mut pixel))
                .ok()?;
            device.CreateBuffer(&desc, None, Some(&mut params)).ok()?;
        }
        Some(Self {
            vertex: vertex?,
            pixel: pixel?,
            params: params?,
        })
    }

    /// Queues the pass from the desktop image `source` into `blocks`.
    pub fn draw(
        &self,
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        source: &ID3D11Texture2D,
        blocks: &Blocks,
        white: f32,
    ) -> Result<(), Failure> {
        let params = Params {
            source: blocks.source,
            target: blocks.target,
            scale: 1.0 / white,
            unused: [0.0; 3],
        };
        let mut view = None;
        unsafe {
            if let Some(copy) = &blocks.copy {
                context.CopySubresourceRegion(copy, 0, 0, 0, 0, source, 0, None);
            }
            let readable = blocks.copy.as_ref().unwrap_or(source);
            device
                .CreateShaderResourceView(readable, None, Some(&mut view))
                .map_err(|error| classify("Reading the HDR desktop", &error))?;
            context.UpdateSubresource(&self.params, 0, None, (&raw const params).cast(), 0, 0);
            context.OMSetRenderTargets(Some(&[Some(blocks.view.clone())]), None);
            context.RSSetViewports(Some(&[D3D11_VIEWPORT {
                Width: blocks.target[0] as f32,
                Height: blocks.target[1] as f32,
                MaxDepth: 1.0,
                ..Default::default()
            }]));
            context.IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetConstantBuffers(0, Some(&[Some(self.params.clone())]));
            context.PSSetShaderResources(0, Some(&[view]));
            context.Draw(3, 0);
            // Neither the desktop image nor the target may stay bound.
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
        }
        Ok(())
    }
}
