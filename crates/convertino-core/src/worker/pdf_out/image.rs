//! Pictures in the PDF: decoded once, placed on the page and written as
//! image XObjects. JPEG is passed through; PNG and GIF are decoded to RGB
//! with a separate alpha channel (a soft mask) when they are not opaque.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

use super::emit::deflate;
use super::layout::{BODY, Ctx, Layouter};
use super::page::{MARGIN, Op};
use super::text::{NO_LINK, Span};
use crate::worker::doc::{Picture, PictureKind, fit_size, jpeg_info};

/// Most pixels one picture may have.
const MAX_PIXELS: u64 = crate::worker::doc::MAX_PIXELS;
/// Most compressed picture bytes one PDF holds.
const MAX_TOTAL: usize = 256 << 20;

/// How a picture's samples are stored.
pub enum Samples {
    /// A JPEG file, passed through (`DCTDecode`).
    Jpeg { bytes: Arc<Vec<u8>>, gray: bool },
    /// Deflated 8-bit RGB, and deflated 8-bit alpha if not fully opaque.
    Flate {
        rgb: Vec<u8>,
        alpha: Option<Vec<u8>>,
    },
}

/// A picture ready to be written.
pub struct PdfImage {
    pub w: u32,
    pub h: u32,
    pub samples: Samples,
}

impl PdfImage {
    fn size(&self) -> usize {
        match &self.samples {
            Samples::Jpeg { bytes, .. } => bytes.len(),
            Samples::Flate { rgb, alpha } => rgb.len() + alpha.as_ref().map_or(0, Vec::len),
        }
    }
}

/// The pictures of a document, each prepared once.
#[derive(Default)]
pub struct ImageStore {
    pub list: Vec<PdfImage>,
    /// By address of the shared bytes (kept alive by `owners`).
    ids: HashMap<usize, Option<usize>>,
    owners: Vec<Arc<Vec<u8>>>,
    total: usize,
}

/// Decodes a PNG or GIF (or an unusual JPEG) to RGB and alpha.
fn decode(kind: PictureKind, data: &[u8]) -> Option<PdfImage> {
    let fmt = match kind {
        PictureKind::Png => ImageFormat::Png,
        PictureKind::Gif => ImageFormat::Gif,
        PictureKind::Jpeg => ImageFormat::Jpeg,
    };
    let mut dec = ImageReader::with_format(Cursor::new(data), fmt)
        .into_decoder()
        .ok()?;
    let (w, h) = dec.dimensions();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return None;
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    limits.max_alloc = Some(MAX_PIXELS * 8);
    dec.set_limits(limits).ok()?;
    let rgba = DynamicImage::from_decoder(dec).ok()?.into_rgba8();
    let n = (w as usize).checked_mul(h as usize)?;
    let mut rgb = Vec::with_capacity(n.checked_mul(3)?);
    let mut alpha = Vec::with_capacity(n);
    for [r, g, b, a] in rgba.as_raw().as_chunks::<4>().0 {
        rgb.extend_from_slice(&[*r, *g, *b]);
        alpha.push(*a);
    }
    drop(rgba);
    let opaque = alpha.iter().all(|a| *a == 255);
    Some(PdfImage {
        w,
        h,
        samples: Samples::Flate {
            rgb: deflate(&rgb),
            alpha: (!opaque).then(|| deflate(&alpha)),
        },
    })
}

/// Prepares a picture: JPEG as is when its header is simple, else decoded.
fn prepare(kind: PictureKind, data: &Arc<Vec<u8>>) -> Option<PdfImage> {
    if kind == PictureKind::Jpeg
        && let Some(j) = jpeg_info(data)
        && j.precision == 8
        && matches!(j.components, 1 | 3)
        && j.width > 0
        && j.height > 0
        && u64::from(j.width) * u64::from(j.height) <= MAX_PIXELS
    {
        return Some(PdfImage {
            w: j.width,
            h: j.height,
            samples: Samples::Jpeg {
                bytes: Arc::clone(data),
                gray: j.components == 1,
            },
        });
    }
    decode(kind, data)
}

impl ImageStore {
    /// The number of a picture's prepared form, preparing it on first use.
    /// `None` when it cannot be decoded or the document holds too much.
    pub fn id(&mut self, kind: PictureKind, data: &Arc<Vec<u8>>) -> Option<usize> {
        let key = Arc::as_ptr(data) as usize;
        if let Some(id) = self.ids.get(&key) {
            return *id;
        }
        let prepared = prepare(kind, data).filter(|p| self.total + p.size() <= MAX_TOTAL);
        let id = prepared.map(|p| {
            self.total += p.size();
            self.list.push(p);
            self.list.len() - 1
        });
        self.owners.push(Arc::clone(data));
        self.ids.insert(key, id);
        id
    }
}

impl Layouter<'_, '_> {
    /// Lays out a picture block: the picture itself when it can be decoded,
    /// otherwise its description in italics.
    pub fn picture_block(&mut self, p: &Picture, ctx: Ctx) {
        if self.place_picture(p, ctx).is_none() {
            let text = if p.alt.trim().is_empty() {
                "[image]"
            } else {
                p.alt.as_str()
            };
            let spans = vec![Span {
                text: text.to_owned(),
                bold: false,
                italic: true,
                mono: false,
                sup: false,
                strike: false,
                link: NO_LINK,
            }];
            let para = self.shaper.shape(&spans, BODY);
            self.paragraph(&para, ctx, BODY, 1.4, false);
            self.gap(6.0);
        }
    }

    fn place_picture(&mut self, p: &Picture, ctx: Ctx) -> Option<()> {
        let (kind, data) = p.data.as_ref()?;
        let id = self.images.id(*kind, data)?;
        let img = self.images.list.get(id)?;
        let max_h = self.page_size().1 - 2.0 * MARGIN;
        let (w, h) = fit_size(p.size_pt, (img.w, img.h), ctx.w, max_h);
        self.gap(4.0);
        self.ensure(h);
        let y = self.y;
        self.page().ops.push(Op::Image {
            x: ctx.x,
            y,
            w,
            h,
            id,
        });
        self.y += h;
        self.gap(6.0);
        Some(())
    }
}
