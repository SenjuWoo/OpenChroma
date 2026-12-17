//! WASAPI loopback of the default render endpoint (ADR-020 item 2).
//!
//! Only `eRender` endpoints are ever opened: the system mix is read through
//! `AUDCLNT_STREAMFLAGS_LOOPBACK` in shared mode. No capture (microphone) endpoint is
//! enumerated or opened. Packets are drained by the caller's timer, not by events.
//! Samples go straight into the caller's sink; nothing here keeps or logs them.

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_E_DEVICE_INVALIDATED, AUDCLNT_E_UNSUPPORTED_FORMAT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, IAudioCaptureClient, IAudioClient,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    eConsole, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::core::GUID;

/// Shared-mode buffer the engine fills between our 10 ms reads.
const BUFFER_HNS: i64 = 2_000_000; // 200 ms
/// Upper bound on packets drained per call, so a misbehaving driver cannot spin us.
const MAX_PACKETS: usize = 64;

const WAVE_FORMAT_PCM: u16 = 1;
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const SUBTYPE_IEEE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

/// Sample encoding of the mix format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sample {
    F32,
    I16,
}

/// The parts of the mix format the mono mixdown needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub sample: Sample,
    pub channels: usize,
    pub rate: u32,
    /// Bytes per frame (all channels).
    pub block: usize,
}

impl Format {
    /// Reads a WAVEFORMATEX or WAVEFORMATEXTENSIBLE; `None` for encodings other than
    /// float32 and int16.
    ///
    /// # Safety
    /// `format` must point to a valid format block as returned by `GetMixFormat`.
    unsafe fn read(format: *const WAVEFORMATEX) -> Option<Self> {
        if format.is_null() {
            return None;
        }
        let base = unsafe { format.read_unaligned() };
        let tag = match base.wFormatTag {
            WAVE_FORMAT_EXTENSIBLE if base.cbSize >= 22 => {
                let extensible = unsafe { format.cast::<WAVEFORMATEXTENSIBLE>().read_unaligned() };
                let sub = extensible.SubFormat;
                if sub == SUBTYPE_IEEE_FLOAT {
                    WAVE_FORMAT_IEEE_FLOAT
                } else if sub == SUBTYPE_PCM {
                    WAVE_FORMAT_PCM
                } else {
                    return None;
                }
            }
            tag => tag,
        };
        Self::from_parts(
            tag,
            base.wBitsPerSample,
            base.nChannels,
            base.nSamplesPerSec,
            base.nBlockAlign,
        )
    }

    /// Validates a plain format description.
    fn from_parts(tag: u16, bits: u16, channels: u16, rate: u32, block: u16) -> Option<Self> {
        let sample = match (tag, bits) {
            (WAVE_FORMAT_IEEE_FLOAT, 32) => Sample::F32,
            (WAVE_FORMAT_PCM, 16) => Sample::I16,
            _ => return None,
        };
        let channels = usize::from(channels);
        let block = usize::from(block);
        let width = if sample == Sample::F32 { 4 } else { 2 };
        (channels > 0 && rate > 0 && block >= channels * width).then_some(Self {
            sample,
            channels,
            rate,
            block,
        })
    }
}

/// Mixes interleaved frames in `bytes` down to mono, one call of `sink` per frame.
pub fn mix_mono(bytes: &[u8], format: Format, sink: &mut impl FnMut(f32)) {
    let scale = 1.0 / format.channels as f32;
    for frame in bytes.chunks_exact(format.block) {
        let mut sum = 0.0;
        match format.sample {
            Sample::F32 => {
                for value in frame.as_chunks::<4>().0.iter().take(format.channels) {
                    sum += f32::from_le_bytes(*value);
                }
            }
            Sample::I16 => {
                for value in frame.as_chunks::<2>().0.iter().take(format.channels) {
                    sum += f32::from(i16::from_le_bytes(*value)) / 32_768.0;
                }
            }
        }
        sink(sum * scale);
    }
}

/// Joins the process's multithreaded COM apartment. Must precede [`Endpoints::new`].
pub fn init_com() -> bool {
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok()
}

/// The device enumerator; finds the default render endpoint.
pub struct Endpoints {
    enumerator: IMMDeviceEnumerator,
}

impl Endpoints {
    pub fn new() -> windows::core::Result<Self> {
        let enumerator = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        Ok(Self { enumerator })
    }

    fn default_render(&self) -> windows::core::Result<IMMDevice> {
        unsafe { self.enumerator.GetDefaultAudioEndpoint(eRender, eConsole) }
    }

    /// Id of the current default render endpoint; `None` when there is none.
    pub fn default_id(&self) -> Option<String> {
        let device = self.default_render().ok()?;
        device_id(&device)
    }

    /// Opens loopback on the current default render endpoint.
    pub fn open(&self) -> windows::core::Result<Loopback> {
        let device = self.default_render()?;
        let id = device_id(&device).unwrap_or_default();
        let client: IAudioClient = unsafe { device.Activate(CLSCTX_ALL, None)? };
        let mix = unsafe { client.GetMixFormat()? };
        let initialized = match unsafe { Format::read(mix) } {
            Some(format) => unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_LOOPBACK,
                    BUFFER_HNS,
                    0,
                    mix,
                    None,
                )
            }
            .map(|()| format),
            None => Err(AUDCLNT_E_UNSUPPORTED_FORMAT.into()),
        };
        unsafe { CoTaskMemFree(Some(mix.cast_const().cast())) };
        let format = initialized?;
        let capture: IAudioCaptureClient = unsafe { client.GetService()? };
        unsafe { client.Start()? };
        Ok(Loopback {
            client,
            capture,
            format,
            id,
        })
    }
}

fn device_id(device: &IMMDevice) -> Option<String> {
    let raw = unsafe { device.GetId() }.ok()?;
    let id = unsafe { raw.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(raw.0.cast_const().cast())) };
    id
}

/// A running loopback stream.
pub struct Loopback {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    format: Format,
    id: String,
}

impl Loopback {
    /// Endpoint id this stream was opened on.
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn rate(&self) -> u32 {
        self.format.rate
    }

    /// Drains every waiting packet into `sink` as mono samples. Returns the frames read.
    pub fn drain(&mut self, sink: &mut impl FnMut(f32)) -> windows::core::Result<usize> {
        let mut total = 0;
        for _ in 0..MAX_PACKETS {
            if unsafe { self.capture.GetNextPacketSize()? } == 0 {
                break;
            }
            let mut data = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            unsafe {
                self.capture
                    .GetBuffer(&mut data, &mut frames, &mut flags, None, None)?;
            }
            let count = frames as usize;
            if data.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
                for _ in 0..count {
                    sink(0.0);
                }
            } else {
                let bytes = unsafe { std::slice::from_raw_parts(data, count * self.format.block) };
                mix_mono(bytes, self.format, sink);
            }
            unsafe { self.capture.ReleaseBuffer(frames)? };
            total += count;
        }
        Ok(total)
    }
}

impl Drop for Loopback {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

/// Whether `error` means the endpoint went away (unplugged, disabled, format change).
pub fn invalidated(error: &windows::core::Error) -> bool {
    error.code() == AUDCLNT_E_DEVICE_INVALIDATED
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(bytes: &[u8], format: Format) -> Vec<f32> {
        let mut out = Vec::new();
        mix_mono(bytes, format, &mut |s| out.push(s));
        out
    }

    #[test]
    fn float_and_int16_frames_mix_to_mono() {
        let stereo_f32 = Format::from_parts(WAVE_FORMAT_IEEE_FLOAT, 32, 2, 48_000, 8).unwrap();
        let mut bytes = Vec::new();
        for (l, r) in [(1.0f32, 0.0f32), (0.5, -0.5), (-1.0, -1.0)] {
            bytes.extend_from_slice(&l.to_le_bytes());
            bytes.extend_from_slice(&r.to_le_bytes());
        }
        assert_eq!(collect(&bytes, stereo_f32), [0.5, 0.0, -1.0]);

        let stereo_i16 = Format::from_parts(WAVE_FORMAT_PCM, 16, 2, 44_100, 4).unwrap();
        let mut bytes = Vec::new();
        for (l, r) in [(16_384i16, 16_384i16), (-32_768, 0)] {
            bytes.extend_from_slice(&l.to_le_bytes());
            bytes.extend_from_slice(&r.to_le_bytes());
        }
        assert_eq!(collect(&bytes, stereo_i16), [0.5, -0.5]);
    }

    #[test]
    fn extensible_formats_are_recognised_and_others_refused() {
        let mut ext = WAVEFORMATEXTENSIBLE::default();
        ext.Format.wFormatTag = WAVE_FORMAT_EXTENSIBLE;
        ext.Format.nChannels = 2;
        ext.Format.nSamplesPerSec = 48_000;
        ext.Format.wBitsPerSample = 32;
        ext.Format.nBlockAlign = 8;
        ext.Format.cbSize = 22;
        ext.SubFormat = SUBTYPE_IEEE_FLOAT;
        let read = |ext: &WAVEFORMATEXTENSIBLE| unsafe {
            Format::read((&raw const *ext).cast::<WAVEFORMATEX>())
        };
        assert_eq!(read(&ext).map(|f| f.sample), Some(Sample::F32));
        ext.SubFormat = SUBTYPE_PCM;
        ext.Format.wBitsPerSample = 16;
        ext.Format.nBlockAlign = 4;
        assert_eq!(read(&ext).map(|f| f.sample), Some(Sample::I16));
        ext.Format.wBitsPerSample = 24;
        assert_eq!(
            read(&ext),
            None,
            "24-bit PCM is not a shared-mode mix format we take"
        );
        assert_eq!(
            Format::from_parts(WAVE_FORMAT_IEEE_FLOAT, 64, 2, 48_000, 16),
            None
        );
        assert_eq!(Format::from_parts(WAVE_FORMAT_PCM, 16, 0, 48_000, 0), None);
    }
}
