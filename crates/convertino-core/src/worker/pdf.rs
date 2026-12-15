//! PDF to pictures and text, in Rust (hayro reads and draws the PDF).

use std::io::Write;
use std::path::Path;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_interpret::hayro_syntax::page::Page;
use hayro::hayro_interpret::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::vello_cpu::Pixmap;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{PixmapSettings, RenderCache, RenderSettings, render};
use image::{ExtendedColorType, ImageEncoder, RgbImage};

use super::{Job, Reporter, WResult, safe_name};
use crate::format::Format;
use crate::protocol::WorkerError;

/// Resolution for rendered pages: sharp on screen, readable when printed.
const DPI: f32 = 150.0;
/// PDF user units per inch.
const POINTS_PER_INCH: f32 = 72.0;
/// Most pages converted from one PDF.
pub(crate) const MAX_PAGES: usize = 5000;
/// Most pixels in one rendered page; larger pages are drawn at a lower
/// resolution instead of being refused.
const MAX_PIXELS: f32 = 64_000_000.0;
/// Longest side of one rendered page, in pixels.
const MAX_SIDE: f32 = 20_000.0;

/// Opens a PDF held in memory. A PDF locked with a password that is not
/// empty is refused as protected; anything unreadable counts as damaged.
pub(crate) fn open(data: Vec<u8>) -> WResult<Pdf> {
    let pdf = Pdf::new(data).map_err(|e| match e {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => WorkerError::Protected,
        _ => WorkerError::Damaged,
    })?;
    let pages = pdf.pages().len();
    if pages == 0 {
        return Err(WorkerError::Damaged);
    }
    if pages > MAX_PAGES {
        return Err(WorkerError::TooLarge);
    }
    Ok(pdf)
}

/// Reads and opens the PDF at `path`.
pub(crate) fn open_file(path: &Path) -> WResult<Pdf> {
    open(std::fs::read(path).map_err(|_| WorkerError::Failed)?)
}

/// The size of a page in points, or `None` for a page that has no usable size.
fn page_size(page: &Page<'_>) -> Option<(f32, f32)> {
    let (w, h) = page.render_dimensions();
    (w.is_finite() && h.is_finite() && w >= 1.0 && h >= 1.0).then_some((w, h))
}

/// Draws one page on white at `scale` pixels per point (lowered when the
/// page would be too big).
pub(crate) fn render_page<'a>(
    page: &'a Page<'a>,
    cache: &RenderCache<'a>,
    settings: &InterpreterSettings,
    scale: f32,
) -> WResult<RgbImage> {
    let (w, h) = page_size(page).ok_or(WorkerError::Damaged)?;
    let fit_side = MAX_SIDE / w.max(h);
    let fit_area = (MAX_PIXELS / (w * h)).sqrt();
    let scale = scale.min(fit_side).min(fit_area);
    let pix = render(
        page,
        cache,
        settings,
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    to_rgb(&pix)
}

/// The opaque page as RGB.
fn to_rgb(pix: &Pixmap) -> WResult<RgbImage> {
    let rgb: Vec<u8> = pix
        .data_as_u8_slice()
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|[r, g, b, _]| [*r, *g, *b])
        .collect();
    RgbImage::from_raw(u32::from(pix.width()), u32::from(pix.height()), rgb)
        .ok_or(WorkerError::Failed)
}

/// Renders the first page so that its longest side is `side` pixels.
pub(crate) fn first_page(path: &Path, side: u32) -> WResult<RgbImage> {
    let pdf = open_file(path)?;
    let pages = pdf.pages();
    let page = pages.first().ok_or(WorkerError::Damaged)?;
    let (w, h) = page_size(page).ok_or(WorkerError::Damaged)?;
    let scale = side as f32 / w.max(h);
    render_page(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        scale,
    )
}

fn encode(img: &RgbImage, to: Format, jpeg_quality: u8, out: &mut impl Write) -> WResult {
    let (w, h) = img.dimensions();
    let done = match to {
        // Pages are mostly flat white, so fast compression keeps files small
        // and saves seconds on a long document.
        Format::Png => image::codecs::png::PngEncoder::new_with_quality(
            out,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        )
        .write_image(img.as_raw(), w, h, ExtendedColorType::Rgb8),
        Format::Jpeg => image::codecs::jpeg::JpegEncoder::new_with_quality(out, jpeg_quality)
            .write_image(img.as_raw(), w, h, ExtendedColorType::Rgb8),
        _ => return Err(WorkerError::Unsupported),
    };
    done.map_err(|_| WorkerError::Failed)
}

fn write_page(img: &RgbImage, to: Format, jpeg_quality: u8, path: &Path) -> WResult {
    let file = std::fs::File::create(path).map_err(|_| WorkerError::Failed)?;
    let mut out = std::io::BufWriter::new(file);
    encode(img, to, jpeg_quality, &mut out)?;
    out.flush().map_err(|_| WorkerError::Failed)
}

/// Renders every page. One page gives one picture; more give a folder.
pub fn to_images(job: &Job, rep: &mut dyn Reporter) -> WResult {
    if !matches!(job.to, Format::Png | Format::Jpeg) {
        return Err(WorkerError::Unsupported);
    }
    let pdf = open_file(&job.input)?;
    let pages = pdf.pages();
    let count = pages.len();
    let cache = RenderCache::new();
    let settings = InterpreterSettings::default();
    let title = safe_name(&job.title);
    let dir = (count > 1).then(|| job.result_dir());
    if let Some(d) = &dir {
        std::fs::create_dir(d).map_err(|_| WorkerError::Failed)?;
    }
    let width = count.to_string().len().max(2);
    for (i, page) in pages.iter().enumerate() {
        let img = render_page(page, &cache, &settings, DPI / POINTS_PER_INCH)?;
        let path = match &dir {
            Some(d) => d.join(format!(
                "{title} page {:0width$}.{}",
                i + 1,
                job.to.extension(),
                width = width
            )),
            None => job.result_file(),
        };
        write_page(&img, job.to, job.options.quality.jpeg(), &path)?;
        rep.progress((i + 1) as f32 / count as f32 * 0.95);
    }
    Ok(())
}

/// PDF to DOCX: the text of every page is put in reading order, regrouped
/// into paragraphs and headings, and written as a Word document. Layout is
/// not kept (the menu says so). Embedded pictures follow the text of their
/// page. A PDF without a text layer, such as a scan, is refused instead of
/// giving a document of pictures only.
pub fn to_docx(job: &Job, rep: &mut dyn Reporter) -> WResult {
    let pdf = open_file(&job.input)?;
    rep.progress(0.1);
    let doc = super::pdf_text::document(&pdf, &job.title, |p| rep.progress(0.1 + p * 0.8))?;
    if !doc
        .blocks
        .iter()
        .any(|b| !matches!(b, super::doc::Block::Image(_)))
    {
        return Err(WorkerError::NoText);
    }
    super::document::write_document(&doc, Format::Docx, &job.result_file())
}
