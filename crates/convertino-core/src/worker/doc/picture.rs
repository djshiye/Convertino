//! Helpers shared by the picture readers and writers: base64, image sizes
//! and the budget that bounds how many picture bytes one document keeps.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use image::{ImageDecoder, ImageFormat, ImageReader};

use super::model::{MAX_PICTURE_BYTES, MAX_PICTURES, PictureKind};

/// Most picture bytes one document keeps in total.
pub const MAX_TOTAL_PICTURE_BYTES: usize = 256 << 20;

/// Most pixels a picture may have for us to decode or place it.
pub const MAX_PIXELS: u64 = 50_000_000;

/// Points per pixel at the browser's 96 dpi.
pub const PT_PER_PX: f32 = 0.75;

/// Counts the pictures a reader keeps, so a document cannot hold an
/// unbounded amount of image data.
#[derive(Debug, Default)]
pub struct Budget {
    count: usize,
    bytes: usize,
}

impl Budget {
    /// Whether another picture of up to `bytes` still fits.
    pub fn allows(&self, bytes: usize) -> bool {
        self.count < MAX_PICTURES
            && bytes <= MAX_PICTURE_BYTES
            && self.bytes.saturating_add(bytes) <= MAX_TOTAL_PICTURE_BYTES
    }

    /// Whether any more pictures with bytes are accepted at all.
    pub fn has_room(&self) -> bool {
        self.allows(0)
    }

    /// Takes a picture's share of the budget.
    pub fn take(&mut self, bytes: usize) {
        self.count += 1;
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding.
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk.first().copied().unwrap_or(0),
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let at = |shift: u32| {
            char::from(
                B64.get(((n >> shift) & 63) as usize)
                    .copied()
                    .unwrap_or(b'A'),
            )
        };
        out.push(at(18));
        out.push(at(12));
        out.push(if chunk.len() > 1 { at(6) } else { '=' });
        out.push(if chunk.len() > 2 { at(0) } else { '=' });
    }
    out
}

/// Decodes standard base64 (whitespace ignored, padding optional). Returns
/// `None` on bad characters or when the result would exceed `max` bytes.
pub fn base64_decode(text: &str, max: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len().min(max.saturating_mul(4) / 3 + 4) / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xFF) as u8);
            if out.len() > max {
                return None;
            }
        }
    }
    Some(out)
}

/// A length such as `120pt`, `2in`, `3cm` or `40px` in points.
pub fn css_points(v: &str) -> Option<f32> {
    let v = v.trim();
    let end = v.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-'))?;
    let n: f32 = v.get(..end)?.parse().ok()?;
    let k = match v.get(end..)?.trim() {
        "pt" => 1.0,
        "in" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "px" => 0.75,
        _ => return None,
    };
    Some(n * k)
}

/// Width, height and component count of a baseline or progressive JPEG,
/// read from its frame header, with the sample precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JpegInfo {
    pub width: u32,
    pub height: u32,
    pub components: u8,
    pub precision: u8,
}

/// Reads a JPEG's frame header (SOF0 to SOF2).
pub fn jpeg_info(d: &[u8]) -> Option<JpegInfo> {
    let mut i = 2usize;
    loop {
        // Skip to the next marker.
        while *d.get(i)? != 0xFF {
            i += 1;
        }
        while *d.get(i)? == 0xFF {
            i += 1;
        }
        let m = *d.get(i)?;
        i += 1;
        match m {
            // Standalone markers have no length.
            0x01 | 0xD0..=0xD8 | 0x00 => continue,
            0xD9 | 0xDA => return None,
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes([*d.get(i)?, *d.get(i + 1)?]));
        if matches!(m, 0xC0..=0xC2) {
            let f = d.get(i + 2..i + 8)?;
            return Some(JpegInfo {
                precision: *f.first()?,
                height: u32::from(u16::from_be_bytes([*f.get(1)?, *f.get(2)?])),
                width: u32::from(u16::from_be_bytes([*f.get(3)?, *f.get(4)?])),
                components: *f.get(5)?,
            });
        }
        if len < 2 {
            return None;
        }
        i += len;
    }
}

/// Pixel size from the header, without decoding. `None` when the header is
/// not understood or the picture is larger than [`MAX_PIXELS`].
pub fn pixel_size(kind: PictureKind, data: &[u8]) -> Option<(u32, u32)> {
    let (w, h) = match kind {
        PictureKind::Jpeg => {
            let j = jpeg_info(data)?;
            (j.width, j.height)
        }
        PictureKind::Png | PictureKind::Gif => {
            let fmt = if kind == PictureKind::Png {
                ImageFormat::Png
            } else {
                ImageFormat::Gif
            };
            ImageReader::with_format(Cursor::new(data), fmt)
                .into_decoder()
                .ok()?
                .dimensions()
        }
    };
    (w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MAX_PIXELS).then_some((w, h))
}

/// The size a picture of `px` pixels should have, in points, never larger
/// than `max_w` wide or `max_h` tall: what the source asked for (`asked`),
/// else its pixel size at 96 dpi. Never enlarged beyond that.
pub fn fit_size(asked: Option<(f32, f32)>, px: (u32, u32), max_w: f32, max_h: f32) -> (f32, f32) {
    let natural = (px.0 as f32 * PT_PER_PX, px.1 as f32 * PT_PER_PX);
    let (w, h) = match asked {
        Some((w, h)) if w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0 => (w, h),
        _ => natural,
    };
    let scale = (max_w / w).min(max_h / h).min(1.0);
    ((w * scale).max(1.0), (h * scale).max(1.0))
}

/// The distinct pictures a writer puts into its output, numbered from 1.
#[derive(Default)]
pub struct Media {
    items: Vec<(PictureKind, Arc<Vec<u8>>)>,
    by_ptr: HashMap<usize, usize>,
}

impl Media {
    /// The number of a picture's file, adding it on first use.
    pub fn add(&mut self, kind: PictureKind, data: &Arc<Vec<u8>>) -> usize {
        let key = Arc::as_ptr(data) as usize;
        if let Some(n) = self.by_ptr.get(&key) {
            return *n;
        }
        self.items.push((kind, Arc::clone(data)));
        self.by_ptr.insert(key, self.items.len());
        self.items.len()
    }

    /// File name of picture `n`, such as `image3.png`.
    pub fn name(n: usize, kind: PictureKind) -> String {
        format!("image{n}.{}", kind.extension())
    }

    /// The pictures with their numbers.
    pub fn files(&self) -> impl Iterator<Item = (usize, PictureKind, &[u8])> {
        self.items
            .iter()
            .enumerate()
            .map(|(i, (k, d))| (i + 1, *k, d.as_slice()))
    }

    /// The shared bytes of picture `n` (empty if there is none).
    pub fn data(&self, n: usize) -> Arc<Vec<u8>> {
        n.checked_sub(1)
            .and_then(|i| self.items.get(i))
            .map_or_else(Arc::default, |(_, d)| Arc::clone(d))
    }

    /// Whether a picture of this kind was added.
    pub fn has(&self, kind: PictureKind) -> bool {
        self.items.iter().any(|(k, _)| *k == kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trips() {
        for n in 0..20u8 {
            let data: Vec<u8> = (0..n).map(|i| i.wrapping_mul(37)).collect();
            let text = base64_encode(&data);
            assert_eq!(base64_decode(&text, 1000).as_deref(), Some(&data[..]));
        }
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert_eq!(base64_decode("TW E=\n", 10).as_deref(), Some(&b"Ma"[..]));
        assert!(base64_decode("TW*E", 10).is_none());
        assert!(base64_decode("TWFuTWFuTWFu", 3).is_none());
    }
}
