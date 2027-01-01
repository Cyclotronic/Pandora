//! Pure-Rust PNG encoder for saving `egui::ColorImage` OpenGL screenshots during visual UI QA
//! without adding extra Cargo dependencies or touching `Cargo.lock`.

use eframe::egui::ColorImage;
use std::io::Write;
use std::path::Path;

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a: u32 = 1;
    let mut b: u32 = 0;
    for &byte in data {
        a = (a + byte as u32) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(payload);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Writes an `egui::ColorImage` to a valid 8-bit RGBA `.png` file on disk.
pub fn save_color_image_png(img: &ColorImage, path: &Path) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let width = img.size[0] as u32;
    let height = img.size[1] as u32;
    let row_bytes = (width as usize) * 4 + 1;
    let mut raw_scanlines = Vec::with_capacity(row_bytes * (height as usize));

    for y in 0..(height as usize) {
        raw_scanlines.push(0u8); // Filter type 0 (None)
        let row_start = y * (width as usize);
        for x in 0..(width as usize) {
            let px = img.pixels[row_start + x].to_srgba_unmultiplied();
            raw_scanlines.extend_from_slice(&px);
        }
    }

    // Wrap raw scanlines in RFC-1950 zlib stream using uncompressed DEFLATE stored blocks (BTYPE=00)
    let mut zlib = Vec::with_capacity(raw_scanlines.len() + (raw_scanlines.len() / 65_535 + 2) * 6);
    zlib.extend_from_slice(&[0x78, 0x01]); // Zlib CMF/FLG (no preset dict, fastest)

    let chunks: Vec<&[u8]> = if raw_scanlines.is_empty() {
        vec![&[]]
    } else {
        raw_scanlines.chunks(65_535).collect()
    };
    for (idx, block) in chunks.iter().enumerate() {
        let is_final = if idx + 1 == chunks.len() { 1u8 } else { 0u8 };
        zlib.push(is_final);
        let len = block.len() as u16;
        let nlen = !len;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&nlen.to_le_bytes());
        zlib.extend_from_slice(block);
    }
    zlib.extend_from_slice(&adler32(&raw_scanlines).to_be_bytes());

    let mut png = Vec::with_capacity(zlib.len() + 128);
    png.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]); // PNG signature

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA, standard filter/interlace
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &zlib);
    write_png_chunk(&mut png, b"IEND", &[]);

    let mut file = std::fs::File::create(path)?;
    file.write_all(&png)?;
    file.flush()
}
