//! The pictures of a PDF: every image a page draws (also inside form
//! XObjects, which the interpreter walks) becomes a picture of the document.
//!
//! A JPEG that is stored as a plain DCT stream is kept byte for byte. Every
//! other image is decoded by hayro (all stream filters, colour spaces and
//! soft masks) and written as PNG, with an alpha channel when it has one.
//! Image masks are skipped, and so are tiny images (spacers).

use std::collections::HashSet;

use hayro::hayro_interpret::hayro_syntax::Filter;
use hayro::hayro_interpret::{CacheKey, Image, ImageData, ImageDrawProps, RasterImage};
use image::{ExtendedColorType, ImageEncoder};

use super::doc::Picture;

/// Largest image kept, in pixels.
const MAX_PIXELS: u64 = 50_000_000;
/// Most pictures kept from one PDF.
const MAX_IMAGES: usize = 500;
/// Most decoded bytes (4 per pixel) taken from one PDF.
const MAX_DECODED: u64 = 256 << 20;
/// Images with a side shorter than this are spacers.
const MIN_SIDE: u32 = 8;

/// Collects the pictures of one PDF, page by page.
#[derive(Default)]
pub(super) struct Sink {
    /// Pictures of the page being read, each with the page position of its
    /// top edge (points, y growing downwards).
    page: Vec<(f32, Picture)>,
    seen: HashSet<u128>,
    kept: usize,
    decoded: u64,
}

impl Sink {
    /// The pictures found since the last call, with their top edges.
    pub(super) fn take_page(&mut self) -> Vec<(f32, Picture)> {
        std::mem::take(&mut self.page)
    }

    /// Considers an image the page draws.
    pub(super) fn add(&mut self, image: &Image<'_, '_>, props: &ImageDrawProps<'_>) {
        let Image::Raster(r) = image else {
            return;
        };
        let (w, h) = (r.width(), r.height());
        let cost = u64::from(w) * u64::from(h) * 4;
        if w < MIN_SIDE
            || h < MIN_SIDE
            || u64::from(w) * u64::from(h) > MAX_PIXELS
            || self.kept >= MAX_IMAGES
            || self.decoded + cost > MAX_DECODED
            || !self.seen.insert(r.cache_key())
        {
            return;
        }
        let [a, b, c, d, _, f] = props.transform.as_coeffs();
        // Top edge: the smallest y of the image's four corners.
        let (fw, fh) = (f64::from(w), f64::from(h));
        let top = [0.0, b * fw, d * fh, b * fw + d * fh]
            .into_iter()
            .fold(f64::MAX, f64::min)
            + f;
        let top = if top.is_finite() { top as f32 } else { 0.0 };
        // The transform maps pixel space to the page.
        let (dw, dh) = (a.hypot(b) as f32 * w as f32, c.hypot(d) as f32 * h as f32);
        let size = (dw.is_finite() && dh.is_finite() && dw > 0.5 && dh > 0.5).then_some((dw, dh));
        let Some(bytes) = encode(r) else {
            return;
        };
        let pic = Picture::with_data("", bytes, size);
        if pic.data.is_some() {
            self.kept += 1;
            self.decoded += cost;
            self.page.push((top, pic));
        }
    }
}

/// The picture's bytes: the stream itself for a plain JPEG, else PNG.
fn encode(r: &RasterImage<'_>) -> Option<Vec<u8>> {
    let stream = r.stream();
    let dict = stream.dict();
    let plain = !["SMask", "Mask", "Decode"]
        .iter()
        .any(|k| dict.contains_key(k));
    if plain && stream.filters().as_slice() == [Filter::DctDecode] {
        let raw = stream.raw_data();
        if jpeg_components(&raw).is_some_and(|n| n == 1 || n == 3) {
            return Some(raw.into_owned());
        }
    }
    let mut out = None;
    r.with_rgba(|img, alpha| out = png(&img, alpha.as_ref()), None);
    out
}

/// Colour components a JPEG declares, if it is a baseline or progressive one.
fn jpeg_components(d: &[u8]) -> Option<u8> {
    if !d.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2usize;
    while i + 4 <= d.len() {
        if *d.get(i)? != 0xFF {
            return None;
        }
        let m = *d.get(i + 1)?;
        match m {
            0xFF => i += 1,
            0xC0..=0xC2 => return d.get(i + 9).copied(),
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xDA => return None,
            _ => {
                let len = usize::from(u16::from_be_bytes([*d.get(i + 2)?, *d.get(i + 3)?]));
                i += 2 + len;
            }
        }
    }
    None
}

fn png(img: &ImageData, alpha: Option<&hayro::hayro_interpret::LumaData>) -> Option<Vec<u8>> {
    let (w, h) = (img.width(), img.height());
    let (w_us, h_us) = (w as usize, h as usize);
    // Alpha of another size is sampled to the picture's size.
    let a_at = |x: usize, y: usize| -> u8 {
        alpha
            .and_then(|a| {
                let (aw, ah) = (a.width as usize, a.height as usize);
                let (ax, ay) = (x * aw / w_us.max(1), y * ah / h_us.max(1));
                a.data.get(ay * aw + ax).copied()
            })
            .unwrap_or(255)
    };
    let (raw, color): (Vec<u8>, ExtendedColorType) = match (img, alpha) {
        (ImageData::Rgb(d), None) => (d.data.clone(), ExtendedColorType::Rgb8),
        (ImageData::Luma(d), None) => (d.data.clone(), ExtendedColorType::L8),
        (ImageData::Rgb(d), Some(_)) => {
            let mut out = Vec::with_capacity(w_us * h_us * 4);
            for (i, px) in d.data.as_chunks::<3>().0.iter().enumerate() {
                out.extend_from_slice(px.as_slice());
                out.push(a_at(i % w_us, i / w_us));
            }
            (out, ExtendedColorType::Rgba8)
        }
        (ImageData::Luma(d), Some(_)) => {
            let mut out = Vec::with_capacity(w_us * h_us * 2);
            for (i, v) in d.data.iter().enumerate() {
                out.push(*v);
                out.push(a_at(i % w_us, i / w_us));
            }
            (out, ExtendedColorType::La8)
        }
    };
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&raw, w, h, color)
        .ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::super::doc::{Block, Document, Inline, Picture, PictureKind};
    use super::super::{pdf, pdf_out, pdf_text};

    fn png_bytes(w: u32, h: u32, alpha: bool) -> Vec<u8> {
        let img = ::image::RgbaImage::from_fn(w, h, |x, y| {
            ::image::Rgba([
                (x * 3) as u8,
                (y * 3) as u8,
                150,
                if alpha && x < 5 { 30 } else { 255 },
            ])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        ::image::DynamicImage::from(img)
            .write_to(&mut out, ::image::ImageFormat::Png)
            .unwrap();
        out.into_inner()
    }

    fn jpeg_bytes(w: u32, h: u32) -> Vec<u8> {
        let img = ::image::RgbImage::from_fn(w, h, |x, y| {
            ::image::Rgb([(x * 3) as u8, 80, (y * 3) as u8])
        });
        let mut out = std::io::Cursor::new(Vec::new());
        ::image::DynamicImage::from(img)
            .write_to(&mut out, ::image::ImageFormat::Jpeg)
            .unwrap();
        out.into_inner()
    }

    fn pictures(doc: &Document) -> Vec<&Picture> {
        doc.blocks
            .iter()
            .filter_map(|b| match b {
                Block::Image(p) => Some(p),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn pictures_of_a_pdf_come_back_as_png_and_jpeg() {
        let text = |t: &str| Block::Paragraph(vec![Inline::Text(t.into())]);
        let jpeg = jpeg_bytes(64, 48);
        let alpha = Picture::with_data("alpha", png_bytes(40, 30, true), Some((120.0, 90.0)));
        let src = Document {
            title: "T".into(),
            blocks: vec![
                text("Intro paragraph MARKER-A."),
                Block::Image(alpha.clone()),
                Block::Image(Picture::with_data("photo", jpeg.clone(), None)),
                // The same picture again (one PDF object), and a spacer.
                Block::Image(alpha),
                Block::Image(Picture::with_data("dot", png_bytes(4, 4, false), None)),
            ],
        };
        let bytes = match pdf_out::render(&src) {
            Ok(b) => b,
            Err(e) => {
                assert_eq!(e, crate::protocol::WorkerError::NoFonts);
                return;
            }
        };
        let doc = pdf_text::document(&pdf::open(bytes).unwrap(), "T", |_| {}).unwrap();
        let pics = pictures(&doc);
        assert_eq!(pics.len(), 2, "{doc:?}");
        let (k0, d0) = pics[0].data.as_ref().unwrap();
        assert_eq!(*k0, PictureKind::Png);
        let decoded = ::image::load_from_memory(d0).unwrap().to_rgba8();
        assert_eq!((decoded.width(), decoded.height()), (40, 30));
        // The soft mask became the alpha channel.
        assert!(decoded.get_pixel(0, 0).0[3] < 100);
        assert_eq!(decoded.get_pixel(20, 10).0[3], 255);
        let (w, h) = pics[0].size_pt.unwrap();
        assert!((w - 120.0).abs() < 2.0 && (h - 90.0).abs() < 2.0, "{w}x{h}");
        let (k1, d1) = pics[1].data.as_ref().unwrap();
        assert_eq!(*k1, PictureKind::Jpeg);
        assert_eq!(d1.as_slice(), jpeg.as_slice(), "the JPEG is kept as is");
        // The text comes first, the pictures after it.
        assert!(matches!(doc.blocks.first(), Some(Block::Paragraph(_))));
    }
}
