//! The HDR path on the software renderer, the shader compiler and a desktop recorder.

use super::*;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

const IDENTITY: DXGI_MODE_ROTATION = DXGI_MODE_ROTATION_IDENTITY;

fn warp() -> Gpu {
    Gpu::create(None, D3D_DRIVER_TYPE_WARP, (0, 0)).expect("software renderer")
}

fn empty() -> Vec<Rgb> {
    vec![[0; 3]; (GRID_WIDTH * GRID_HEIGHT) as usize]
}

/// FP16 of a value: zero below the normal numbers, infinity and NaN kept.
fn half(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = (bits >> 16) as u16 & 0x8000;
    match v.abs() {
        a if a.is_nan() => 0x7e00,
        a if a < 6.2e-5 => sign,
        a if a > 65504.0 => sign | 0x7c00,
        _ => sign | (((bits & 0x7fff_ffff) >> 13) - (112 << 10)) as u16,
    }
}

/// Runs a synthetic scRGB desktop through the real GPU path. `flags`: how the driver
/// hands the desktop image out.
fn capture_as(
    gpu: &mut Gpu,
    flags: D3D11_BIND_FLAG,
    (width, height): (u32, u32),
    white: f32,
    pixel: impl Fn(u32, u32) -> [f32; 3],
) -> Vec<Rgb> {
    let mut data = Vec::new();
    for y in 0..height {
        for x in 0..width {
            let [r, g, b] = pixel(x, y).map(half);
            data.extend([r, g, b, 0x3c00]);
        }
    }
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BindFlags: flags.0 as u32,
        ..Default::default()
    };
    let texture = create_texture(&gpu.device, &desc).unwrap();
    unsafe {
        gpu.context
            .UpdateSubresource(&texture, 0, None, data.as_ptr().cast(), width * 8, 0);
    }
    let mut cells = empty();
    gpu.queue(&texture, IDENTITY, || white).unwrap();
    gpu.read(&mut cells, IDENTITY).unwrap();
    cells
}

fn capture(
    gpu: &mut Gpu,
    size: (u32, u32),
    white: f32,
    pixel: impl Fn(u32, u32) -> [f32; 3],
) -> Vec<Rgb> {
    capture_as(gpu, D3D11_BIND_SHADER_RESOURCE, size, white, pixel)
}

#[test]
fn sdr_colours_on_an_hdr_desktop_stay_as_they_are() {
    // sRGB 188 is half of the light of white and 127 a fifth, wherever the brightness
    // slider puts white.
    for (white, size) in [(1.0, (256, 144)), (2.75, (2560, 1440)), (6.0, (1366, 768))] {
        for flags in [D3D11_BIND_SHADER_RESOURCE, D3D11_BIND_RENDER_TARGET] {
            let mut gpu = warp();
            let grid = capture_as(&mut gpu, flags, size, white, |x, _| {
                if x < size.0 / 2 {
                    [white, white * 0.5, 0.0]
                } else {
                    [white * 0.2122, 0.0, white]
                }
            });
            assert!(gpu.tone.is_some(), "the shader must run");
            assert_eq!(grid[0], [255, 188, 0], "white {white} {size:?}");
            assert_eq!(grid[575], [127, 0, 255], "white {white} {size:?}");
        }
    }
}

#[test]
fn the_desktop_image_may_lose_and_regain_shader_access() {
    let mut gpu = warp();
    for flags in [
        D3D11_BIND_SHADER_RESOURCE,
        D3D11_BIND_RENDER_TARGET,
        D3D11_BIND_SHADER_RESOURCE,
    ] {
        let grid = capture_as(&mut gpu, flags, (640, 360), 2.0, |_, _| [2.0, 1.0, 0.0]);
        assert_eq!(grid[0], [255, 188, 0], "{flags:?}");
    }
}

#[test]
fn a_failing_shader_pass_is_left_out_the_next_time() {
    let mut gpu = warp();
    let size = (640, 360);
    let orange = |_, _| [2.0, 1.0, 0.0];
    capture(&mut gpu, size, 2.0, orange);
    let lost = gpu.without_tone(Failure::new(Fault::DeviceLost, "device"));
    assert_eq!(lost.fault, Fault::DeviceLost);
    assert!(
        gpu.tone.is_some(),
        "a lost device says nothing about the shader"
    );
    let _ = gpu.without_tone(Failure::new(Fault::Other, "shader"));
    let grid = capture(&mut gpu, size, 2.0, orange);
    assert!(gpu.tone.is_none());
    assert_eq!(
        grid[0],
        [255, 188, 0],
        "flat colours are the same without it"
    );
}

#[test]
fn a_small_hdr_highlight_counts_by_its_area() {
    let mut gpu = warp();
    let size = (2560, 1440);
    let dark = 2.75 * 0.0331; // sRGB 51
    let quiet = capture(&mut gpu, size, 2.75, |_, _| [dark; 3]);
    assert_eq!(quiet[0], [51; 3]);
    // A sparkle of 8 x 8 pixels in the first cell of 80 x 80.
    for level in [2.75, 12.5, 125.0, f32::INFINITY] {
        let lit = capture(&mut gpu, size, 2.75, |x, y| {
            if x < 8 && y < 8 {
                [level; 3]
            } else {
                [dark; 3]
            }
        });
        assert!((52..=54).contains(&lit[0][0]), "{level}: {:?}", lit[0]);
        assert_eq!(lit[2], [51; 3]);
    }
    // What averaging linear light made of the same picture.
    let mean = 0.01 * 125.0 + 0.99 * dark;
    assert!(Encoding::ScRgb(2.75).encode([mean; 3])[0] > 150);
}

#[test]
fn hdr_keeps_the_hue_and_survives_odd_values() {
    let mut gpu = warp();
    let size = (640, 360);
    let grid = capture(&mut gpu, size, 2.0, |x, _| match x * 4 / size.0 {
        0 => [20.0, 10.0, 0.0],
        1 => [-1.0, 1.0, f32::NAN],
        _ => [0.0; 3],
    });
    assert_eq!(grid[0], [255, 188, 0], "10 times white, same hue");
    assert_eq!(grid[10], [0, 188, 0], "outside sRGB");
    assert_eq!(grid[31], [0; 3]);
}

/// Writes the shader files the build includes.
#[test]
#[ignore = "run after editing tone.hlsl"]
fn compile_tone_shader() {
    use windows::Win32::Graphics::Direct3D::{Fxc::*, ID3DBlob};
    use windows::core::PCSTR;
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/capture/dxgi/");
    let source = std::fs::read(format!("{dir}tone.hlsl")).unwrap();
    let bytes = |blob: &ID3DBlob| unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
            .to_vec()
    };
    for (entry, model) in [(c"vs", c"vs_4_0"), (c"ps", c"ps_4_0")] {
        let (mut code, mut errors) = (None, None);
        let result = unsafe {
            D3DCompile(
                source.as_ptr().cast(),
                source.len(),
                PCSTR::null(),
                None,
                None,
                PCSTR(entry.as_ptr().cast()),
                PCSTR(model.as_ptr().cast()),
                D3DCOMPILE_OPTIMIZATION_LEVEL3 | D3DCOMPILE_ENABLE_STRICTNESS,
                0,
                &mut code,
                Some(&mut errors),
            )
        };
        let errors = errors.map(|e| String::from_utf8_lossy(&bytes(&e)).into_owned());
        result.unwrap_or_else(|e| panic!("{e}: {errors:?}"));
        let name = entry.to_str().unwrap();
        std::fs::write(format!("{dir}tone_{name}.cso"), bytes(&code.unwrap())).unwrap();
    }
}

/// Records the real desktop with the 0.7.0 HDR path and the current one side by side:
/// `OPENCHROMA_RECORD=<file> [OPENCHROMA_SECONDS=20] cargo test -p chroma-engine
/// record_desktop -- --ignored`. One line per picture: milliseconds, desktop updates
/// since the last one, the old grid, the new grid (hex).
#[test]
#[ignore = "records the real desktop"]
fn record_desktop() {
    use std::fmt::Write as _;
    let file = std::env::var("OPENCHROMA_RECORD").expect("OPENCHROMA_RECORD");
    let seconds = std::env::var("OPENCHROMA_SECONDS").map_or(20, |s| s.parse().unwrap());
    // Without it Windows only hands out the 8-bit picture.
    unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }.unwrap();
    let mut source = Dxgi::default();
    source.open(0).unwrap();
    let Dxgi { duplication, gpu } = &mut source;
    let (duplication, gpu) = (duplication.as_mut().unwrap(), gpu.as_mut().unwrap());
    let rotation = duplication.rotation;
    let mut old: Option<Textures> = None;
    let mut out = String::new();
    let start = Instant::now();
    let mut due = start;
    let mut grids = [empty(), empty()];
    while start.elapsed().as_secs() < seconds {
        std::thread::sleep(due.saturating_duration_since(Instant::now()));
        let (mut info, mut resource) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
        let api = &duplication.duplication;
        if let Err(error) = unsafe { api.AcquireNextFrame(250, &mut info, &mut resource) } {
            assert_eq!(error.code(), DXGI_ERROR_WAIT_TIMEOUT, "{error}");
            continue;
        }
        if info.LastPresentTime != 0 {
            due = Instant::now() + Duration::from_micros(16_667);
            let ms = start.elapsed().as_secs_f64() * 1000.0;
            let texture = texture_of(resource).unwrap();
            let white = duplication.white.level();
            gpu.queue(&texture, rotation, || white).unwrap();
            gpu.read(&mut grids[1], rotation).unwrap();
            // The old path: mip levels of linear light, white at 160 nits.
            let tone = gpu.tone.take();
            let current = std::mem::replace(&mut gpu.textures, old.take());
            if gpu.textures.is_none() {
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                unsafe { texture.GetDesc(&mut desc) };
                println!(
                    "{:?}, bind {:#x}, white {white}",
                    desc.Format, desc.BindFlags
                );
                gpu.textures = Some(Textures::new(&gpu.device, desc, rotation, false).unwrap());
            }
            gpu.queue(&texture, rotation, || 2.0).unwrap();
            gpu.read(&mut grids[0], rotation).unwrap();
            old = std::mem::replace(&mut gpu.textures, current);
            gpu.tone = tone;
            write!(out, "{ms:.1} {}", info.AccumulatedFrames).unwrap();
            for grid in &grids {
                out.push(' ');
                for v in grid.iter().flatten() {
                    write!(out, "{v:02x}").unwrap();
                }
            }
            out.push('\n');
        }
        unsafe { duplication.duplication.ReleaseFrame() }.unwrap();
    }
    std::fs::write(file, out).unwrap();
}
