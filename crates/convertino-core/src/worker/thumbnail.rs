//! Small previews for the ring's hub (design spec 5.6), made inside the
//! sandbox. The result is raw RGBA8 with a fixed header, never an image
//! file, so the app never runs a decoder on untrusted bytes:
//!
//! ```text
//! u32 LE width (1–256), u32 LE height (1–256), width × height × 4 bytes
//! ```

use std::path::Path;

use image::DynamicImage;

use super::{WResult, command, image as pictures, media, scratch};
use crate::format::{Family, Format};
use crate::protocol::WorkerError;
use crate::tools::Tool;

/// Longest side of a preview, in pixels.
pub const MAX_SIDE: u32 = 256;

/// Encodes a preview in the wire format.
pub fn encode(img: &DynamicImage) -> Vec<u8> {
    let small = if img.width() > MAX_SIDE || img.height() > MAX_SIDE {
        img.thumbnail(MAX_SIDE, MAX_SIDE)
    } else {
        img.clone()
    };
    let rgba = small.to_rgba8();
    let mut out = Vec::with_capacity(8 + rgba.as_raw().len());
    out.extend_from_slice(&rgba.width().to_le_bytes());
    out.extend_from_slice(&rgba.height().to_le_bytes());
    out.extend_from_slice(rgba.as_raw());
    out
}

/// Makes the preview picture for `input`.
pub fn picture(from: Format, input: &Path) -> WResult<DynamicImage> {
    match from.family() {
        // The usual loader, with its 250-megapixel and allocation limits.
        Family::Image => pictures::load(from, input).map(|(img, _)| img),
        Family::Video => frame(input, true),
        Family::Audio => frame(input, false),
        _ if from == Format::Pdf => pdf_page(input),
        _ => Err(WorkerError::Unsupported),
    }
}

/// One frame of a video at 10% of its length, or an audio file's cover.
fn frame(input: &Path, video: bool) -> WResult<DynamicImage> {
    let probe = media::probe_file(input)?;
    let dir = scratch("thumb")?;
    let png = dir.path().join("frame.png");
    let mut cmd = command(Tool::Ffmpeg)?;
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error"]);
    cmd.args(["-protocol_whitelist", "file"]);
    let map = if video {
        if probe.duration.is_none() && !probe.has_video() {
            return Err(WorkerError::Damaged);
        }
        if let Some(d) = probe.duration {
            cmd.args(["-ss", &format!("{:.3}", d * 0.1)]);
        }
        "0:V:0".to_owned()
    } else {
        format!("0:{}", probe.cover_index().ok_or(WorkerError::Unsupported)?)
    };
    cmd.arg("-i").arg(input);
    cmd.args(["-map", &map, "-frames:v", "1"]);
    cmd.args([
        "-vf",
        "scale=w='min(256,iw)':h='min(256,ih)':force_original_aspect_ratio=decrease",
        "-y",
    ]);
    cmd.arg(&png);
    let ok = cmd
        .status()
        .map_err(|_| WorkerError::Missing(Tool::Ffmpeg))?;
    if !ok.success() {
        return Err(WorkerError::Damaged);
    }
    pictures::load_raster(&png).map(|(img, _)| img)
}

/// The first page of a PDF, at most 256 pixels on its longest side.
fn pdf_page(input: &Path) -> WResult<DynamicImage> {
    let dir = scratch("thumb")?;
    let prefix = dir.path().join("page");
    let ok = command(Tool::Pdftoppm)?
        .args([
            "-f",
            "1",
            "-l",
            "1",
            "-singlefile",
            "-png",
            "-scale-to",
            "256",
        ])
        .arg(input)
        .arg(&prefix)
        .status()
        .map_err(|_| WorkerError::Missing(Tool::Pdftoppm))?;
    if !ok.success() {
        return Err(WorkerError::Damaged);
    }
    pictures::load_raster(&dir.path().join("page.png")).map(|(img, _)| img)
}

/// Makes the preview and returns it in the wire format.
pub fn thumbnail(from: Format, input: &Path) -> WResult<Vec<u8>> {
    picture(from, input).map(|img| encode(&img))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_small_and_large() {
        let big = DynamicImage::ImageRgb8(image::RgbImage::new(1000, 500));
        let b = encode(&big);
        assert_eq!(&b[..8], &[0, 1, 0, 0, 128, 0, 0, 0]);
        assert_eq!(b.len(), 8 + 256 * 128 * 4);
        let small = DynamicImage::ImageRgba8(image::RgbaImage::new(3, 2));
        assert_eq!(encode(&small).len(), 8 + 3 * 2 * 4);
    }

    #[test]
    fn images_are_shrunk_and_others_refused() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.png");
        image::RgbImage::new(600, 300).save(&p).unwrap();
        let t = thumbnail(Format::Png, &p).unwrap();
        assert_eq!(&t[..8], &[0, 1, 0, 0, 128, 0, 0, 0]);
        assert_eq!(thumbnail(Format::Docx, &p), Err(WorkerError::Unsupported));
        let bomb = d.path().join("bomb.png");
        std::fs::write(&bomb, bomb_png()).unwrap();
        assert_eq!(thumbnail(Format::Png, &bomb), Err(WorkerError::TooLarge));
    }

    /// A PNG header claiming 100000 × 100000 pixels.
    pub(crate) fn bomb_png() -> Vec<u8> {
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&100_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut crc_data = b"IHDR".to_vec();
        crc_data.extend_from_slice(&ihdr);
        let crc = crc32(&crc_data);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&13u32.to_be_bytes());
        png.extend_from_slice(&crc_data);
        png.extend_from_slice(&crc.to_be_bytes());
        png
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut c = 0xFFFF_FFFFu32;
        for b in data {
            c ^= u32::from(*b);
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }
}
