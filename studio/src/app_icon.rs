//! Writes `assets/openchroma.ico`, the icon embedded in every OpenChroma executable,
//! from the procedural brand ring. Run after changing the brand:
//! `cargo test -p chroma-studio write_app_icon -- --ignored`.

use chroma_core::brand;

const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn png(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(rgba.len() + size as usize);
    for row in rgba.chunks_exact(size as usize * 4) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    let chunk = |out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    };
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&size.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(
        &mut out,
        b"IDAT",
        &miniz_oxide::deflate::compress_to_vec_zlib(&raw, 10),
    );
    chunk(&mut out, b"IEND", &[]);
    out
}

/// 32-bit DIB as stored in an .ico: header with doubled height, BGRA rows bottom-up,
/// then an all-zero AND mask (alpha carries the shape).
fn dib(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mask_row = (size as usize).div_ceil(32) * 4;
    let mut out = Vec::new();
    for v in [40u32, size, size * 2] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    let image = size * size * 4 + mask_row as u32 * size;
    out.extend_from_slice(&image.to_le_bytes());
    out.extend_from_slice(&[0u8; 16]);
    for row in rgba.chunks_exact(size as usize * 4).rev() {
        for px in row.as_chunks::<4>().0 {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    out.resize(out.len() + mask_row * size as usize, 0);
    out
}

pub fn ico() -> Vec<u8> {
    let images: Vec<(u32, Vec<u8>)> = SIZES
        .iter()
        .map(|&s| {
            let rgba = brand::icon_rgba(s);
            (
                s,
                if s >= 256 {
                    png(s, &rgba)
                } else {
                    dib(s, &rgba)
                },
            )
        })
        .collect();
    let mut out = vec![0, 0, 1, 0];
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, data) in &images {
        let b = if *size >= 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[b, b, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&32u16.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in images {
        out.extend_from_slice(&data);
    }
    out
}

#[test]
fn crc_matches_the_png_reference() {
    assert_eq!(crc32(b"IEND"), 0xAE42_6082);
}

#[test]
fn ico_directory_points_inside_the_file() {
    let ico = ico();
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    assert_eq!(count, SIZES.len());
    for i in 0..count {
        let at = 6 + i * 16;
        let len = u32::from_le_bytes(ico[at + 8..at + 12].try_into().unwrap()) as usize;
        let off = u32::from_le_bytes(ico[at + 12..at + 16].try_into().unwrap()) as usize;
        assert!(off + len <= ico.len());
    }
}

#[test]
#[ignore = "writes assets/openchroma.ico"]
fn write_app_icon() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/openchroma.ico");
    std::fs::write(&path, ico()).unwrap();
}
