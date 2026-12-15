//! Picture conversions in Rust, plus picture-to-PDF.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, Limits, RgbImage};

use super::{Job, Reporter, WResult, run_tool, scratch};
use crate::format::Format;
use crate::options::Options;
use crate::protocol::WorkerError;
use crate::tools::Tool;

/// Largest picture side accepted, in pixels.
const MAX_SIDE: u32 = 30_000;
/// Largest decoded picture, in bytes.
const MAX_ALLOC: u64 = 1 << 30;
/// SVG drawings are rendered so their longest side is at least this many pixels.
const SVG_MIN_SIDE: f32 = 1024.0;

/// Converts between picture formats.
pub fn convert(job: &Job, rep: &mut dyn Reporter) -> WResult {
    let pic = load(job.from, &job.input)?;
    rep.progress(0.5);
    let out = job.result_file();
    let meta = Meta {
        icc: pic.icc.as_deref(),
        exif: pic.exif.as_deref().filter(|_| job.options.keep_location),
    };
    save(
        &pic.img,
        meta,
        job.to,
        lossy_source(job.from),
        job.options,
        &out,
    )?;
    super::ensure_output(&out)
}

/// Whether the source already threw detail away, so a lossy target is fine.
fn lossy_source(f: Format) -> bool {
    matches!(f, Format::Jpeg | Format::Heic | Format::Avif)
}

/// Largest picture accepted, in pixels (design spec section 11).
const MAX_PIXELS: u64 = 250_000_000;

/// A decoded picture with the metadata that may be carried over.
#[derive(Debug)]
pub(crate) struct Picture {
    /// The pixels, already turned upright.
    pub img: DynamicImage,
    /// Its colour profile, if it has one.
    pub icc: Option<Vec<u8>>,
    /// Its EXIF block (which can hold GPS location), with the orientation
    /// reset to upright since the pixels are turned already.
    pub exif: Option<Vec<u8>>,
}

/// Metadata to write into a converted picture.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Meta<'a> {
    /// Colour profile.
    pub icc: Option<&'a [u8]>,
    /// EXIF block; only passed when the person chose to keep location data.
    pub exif: Option<&'a [u8]>,
}

/// Decodes a picture, applying its EXIF orientation and keeping its colour
/// profile and EXIF block. HEIC and AVIF go through libheif; SVG is
/// rendered with resvg. The caller decides whether EXIF (and so GPS
/// location) reaches the output: only with "Remove location" off.
pub(crate) fn load(from: Format, input: &Path) -> WResult<Picture> {
    match from {
        Format::Heic | Format::Avif => load_heif(input),
        Format::Svg => load_svg(input).map(|img| Picture {
            img,
            icc: None,
            exif: None,
        }),
        Format::Jxl => load_jxl(input),
        _ => load_raster(input),
    }
}

fn limits() -> Limits {
    let mut l = Limits::default();
    l.max_image_width = Some(MAX_SIDE);
    l.max_image_height = Some(MAX_SIDE);
    l.max_alloc = Some(MAX_ALLOC);
    l
}

pub(crate) fn load_raster(input: &Path) -> WResult<Picture> {
    let mut reader = ImageReader::open(input)
        .map_err(|_| WorkerError::Failed)?
        .with_guessed_format()
        .map_err(|_| WorkerError::Damaged)?;
    reader.limits(limits());
    let mut decoder = reader.into_decoder().map_err(map_image_err)?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(WorkerError::TooLarge);
    }
    let mut exif = decoder.exif_metadata().ok().flatten();
    let orientation = decoder.orientation().ok();
    let icc = decoder.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(decoder).map_err(map_image_err)?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    if let Some(e) = exif.as_mut() {
        // The pixels are upright now; a kept orientation would turn them twice.
        let _ = image::metadata::Orientation::remove_from_exif_chunk(e);
    }
    Ok(Picture { img, icc, exif })
}

/// JPEG XL through jxl-oxide (Rust): its decoder plugs into `image`, so
/// limits, orientation and the colour profile work as for other formats.
fn load_jxl(input: &Path) -> WResult<Picture> {
    let file = std::fs::File::open(input).map_err(|_| WorkerError::Failed)?;
    let mut decoder = jxl_oxide::integration::JxlDecoder::new(std::io::BufReader::new(file))
        .map_err(|_| WorkerError::Damaged)?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PIXELS || w > MAX_SIDE || h > MAX_SIDE {
        return Err(WorkerError::TooLarge);
    }
    decoder.set_limits(limits()).map_err(map_image_err)?;
    let mut exif = decoder.exif_metadata().ok().flatten();
    let orientation = decoder.orientation().ok();
    let icc = decoder.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(decoder).map_err(map_image_err)?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    if let Some(e) = exif.as_mut() {
        // The pixels are upright now; a kept orientation would turn them twice.
        let _ = image::metadata::Orientation::remove_from_exif_chunk(e);
    }
    Ok(Picture { img, icc, exif })
}

fn map_image_err(e: image::ImageError) -> WorkerError {
    match e {
        image::ImageError::Limits(_) => WorkerError::TooLarge,
        _ => WorkerError::Damaged,
    }
}

fn load_heif(input: &Path) -> WResult<Picture> {
    let dir = scratch("heif")?;
    let out = dir.path().join("decoded.png");
    run_tool(Tool::HeifConvert, [input.as_os_str(), out.as_os_str()]).map_err(|e| match e {
        WorkerError::Failed => WorkerError::Damaged,
        other => other,
    })?;
    // Files holding several pictures are written as decoded-1.png, decoded-2.png...
    let first = if out.is_file() {
        out
    } else {
        let mut pngs: Vec<_> = std::fs::read_dir(dir.path())
            .map_err(|_| WorkerError::Failed)?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "png"))
            .collect();
        pngs.sort();
        pngs.into_iter().next().ok_or(WorkerError::Damaged)?
    };
    load_raster(&first)
}

fn load_svg(input: &Path) -> WResult<DynamicImage> {
    use resvg::{tiny_skia, usvg};
    let data = std::fs::read(input).map_err(|_| WorkerError::Failed)?;
    let mut opt = usvg::Options {
        // Never read other files: only images embedded as data: URLs are drawn.
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
            resolve_string: Box::new(|_, _| None),
        },
        ..usvg::Options::default()
    };
    opt.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_data(&data, &opt).map_err(|_| WorkerError::Damaged)?;
    let size = tree.size();
    let longest = size.width().max(size.height());
    if !(longest.is_finite() && longest > 0.0) {
        return Err(WorkerError::Damaged);
    }
    let scale = (SVG_MIN_SIDE / longest).max(1.0).min(8192.0 / longest);
    let w = (size.width() * scale).ceil().max(1.0) as u32;
    let h = (size.height() * scale).ceil().max(1.0) as u32;
    let mut pixmap = tiny_skia::Pixmap::new(w, h).ok_or(WorkerError::TooLarge)?;
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for px in pixmap.pixels() {
        let c = px.demultiply();
        rgba.extend_from_slice(&[c.red(), c.green(), c.blue(), c.alpha()]);
    }
    image::RgbaImage::from_raw(w, h, rgba)
        .map(DynamicImage::ImageRgba8)
        .ok_or(WorkerError::Failed)
}

/// Lays a picture with transparency onto white, for formats without alpha.
pub(crate) fn flatten(img: &DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.to_rgb8();
    }
    let rgba = img.to_rgba8();
    let mut out = RgbImage::new(rgba.width(), rgba.height());
    for (o, p) in out.pixels_mut().zip(rgba.pixels()) {
        let a = u16::from(p.0[3]);
        for (dst, src) in o.0.iter_mut().zip(p.0) {
            let c = u16::from(src);
            *dst = ((c * a + 255 * (255 - a) + 127) / 255) as u8;
        }
    }
    out
}

fn create(out: &Path) -> WResult<BufWriter<File>> {
    File::create(out)
        .map(BufWriter::new)
        .map_err(|_| WorkerError::Failed)
}

/// `webp` (as libwebp wrote it) with an EXIF chunk added, in WebP's
/// extended layout: a VP8X header with the EXIF flag, the picture, then
/// the EXIF chunk. `None` if `webp` isn't laid out as expected.
pub(crate) fn webp_with_exif(
    webp: &[u8],
    (w, h): (u32, u32),
    alpha: bool,
    exif: &[u8],
) -> Option<Vec<u8>> {
    const EXIF_FLAG: u8 = 0x08;
    const ALPHA_FLAG: u8 = 0x10;
    if webp.get(..4)? != b"RIFF" || webp.get(8..12)? != b"WEBP" {
        return None;
    }
    let chunks = webp.get(12..)?;
    let mut out = b"RIFF\0\0\0\0WEBP".to_vec();
    if chunks.get(..4)? == b"VP8X" {
        // Already extended (lossy with alpha): set the flag.
        let mut c = chunks.to_vec();
        *c.get_mut(8)? |= EXIF_FLAG;
        out.extend_from_slice(&c);
    } else {
        if w == 0 || h == 0 || w > 1 << 24 || h > 1 << 24 {
            return None;
        }
        out.extend_from_slice(b"VP8X");
        out.extend_from_slice(&10u32.to_le_bytes());
        out.push(EXIF_FLAG | if alpha { ALPHA_FLAG } else { 0 });
        out.extend_from_slice(&[0, 0, 0]);
        out.extend_from_slice(&(w - 1).to_le_bytes()[..3]);
        out.extend_from_slice(&(h - 1).to_le_bytes()[..3]);
        out.extend_from_slice(chunks);
    }
    out.extend_from_slice(b"EXIF");
    out.extend_from_slice(&u32::try_from(exif.len()).ok()?.to_le_bytes());
    out.extend_from_slice(exif);
    if exif.len() % 2 == 1 {
        out.push(0);
    }
    let size = u32::try_from(out.len() - 8).ok()?.to_le_bytes();
    out.get_mut(4..8)?.copy_from_slice(&size);
    Some(out)
}

/// Encodes `img` as `to` at `out`, at the quality in `options`. EXIF in
/// `meta` is written where the format can hold it (JPEG, PNG, WebP, AVIF).
pub(crate) fn save(
    img: &DynamicImage,
    meta: Meta<'_>,
    to: Format,
    lossy_ok: bool,
    options: Options,
    out: &Path,
) -> WResult {
    let Meta { icc, exif } = meta;
    let q = options.quality;
    let mut w = create(out)?;
    match to {
        Format::Png => {
            let img = match img {
                DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => {
                    DynamicImage::ImageRgba16(img.to_rgba16())
                }
                other => other.clone(),
            };
            let mut enc = image::codecs::png::PngEncoder::new(&mut w);
            if let Some(p) = icc {
                // A profile the encoder rejects is dropped, not fatal.
                let _ = enc.set_icc_profile(p.to_vec());
            }
            if let Some(e) = exif {
                let _ = enc.set_exif_metadata(e.to_vec());
            }
            img.write_with_encoder(enc).map_err(fail)?;
        }
        Format::Jpeg => {
            let rgb = flatten(img);
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, q.jpeg());
            if let Some(p) = icc {
                let _ = enc.set_icc_profile(p.to_vec());
            }
            if let Some(e) = exif {
                let _ = enc.set_exif_metadata(e.to_vec());
            }
            enc.write_image(
                &rgb,
                rgb.width(),
                rgb.height(),
                image::ExtendedColorType::Rgb8,
            )
            .map_err(fail)?;
        }
        Format::Webp => {
            let rgba = img.to_rgba8();
            let enc = webp::Encoder::from_rgba(&rgba, rgba.width(), rgba.height());
            // Lossless sources stay lossless, except when the person asked
            // for smaller files.
            let mem = if lossy_ok || q == crate::options::Quality::Smaller {
                enc.encode(q.webp())
            } else {
                enc.encode_lossless()
            };
            if mem.is_empty() {
                return Err(WorkerError::Failed);
            }
            let alpha = img.color().has_alpha();
            match exif.and_then(|e| webp_with_exif(&mem, rgba.dimensions(), alpha, e)) {
                Some(with) => w.write_all(&with).map_err(fail)?,
                None => w.write_all(&mem).map_err(fail)?,
            }
        }
        Format::Avif => {
            let rgba = img.to_rgba8();
            let mut enc =
                image::codecs::avif::AvifEncoder::new_with_speed_quality(&mut w, 8, q.avif());
            if let Some(e) = exif {
                let _ = enc.set_exif_metadata(e.to_vec());
            }
            enc.write_image(
                &rgba,
                rgba.width(),
                rgba.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(fail)?;
        }
        Format::Gif => {
            let rgba = img.to_rgba8();
            let mut enc = image::codecs::gif::GifEncoder::new_with_speed(&mut w, 10);
            enc.encode_frame(image::Frame::new(rgba)).map_err(fail)?;
        }
        Format::Bmp => {
            let rgb = flatten(img);
            image::codecs::bmp::BmpEncoder::new(&mut w)
                .write_image(
                    &rgb,
                    rgb.width(),
                    rgb.height(),
                    image::ExtendedColorType::Rgb8,
                )
                .map_err(fail)?;
        }
        Format::Tiff => {
            let img = if img.color().has_alpha() {
                DynamicImage::ImageRgba8(img.to_rgba8())
            } else {
                DynamicImage::ImageRgb8(img.to_rgb8())
            };
            // TIFF needs a seekable writer.
            let mut buf = std::io::Cursor::new(Vec::new());
            img.write_to(&mut buf, image::ImageFormat::Tiff)
                .map_err(fail)?;
            w.write_all(buf.get_ref()).map_err(fail)?;
        }
        Format::Ico => {
            let icon = if img.width() > 256 || img.height() > 256 {
                img.resize(256, 256, image::imageops::FilterType::Lanczos3)
            } else {
                img.clone()
            };
            let rgba = icon.to_rgba8();
            image::codecs::ico::IcoEncoder::new(&mut w)
                .write_image(
                    &rgba,
                    rgba.width(),
                    rgba.height(),
                    image::ExtendedColorType::Rgba8,
                )
                .map_err(fail)?;
        }
        _ => return Err(WorkerError::Unsupported),
    }
    w.flush().map_err(fail)
}

fn fail<E>(_: E) -> WorkerError {
    WorkerError::Failed
}

/// Puts a picture on one PDF page.
pub fn to_pdf(job: &Job, rep: &mut dyn Reporter) -> WResult {
    let raw = std::fs::read(&job.input).map_err(|_| WorkerError::Failed)?;
    let img = load(job.from, &job.input)?.img;
    rep.progress(0.5);
    let (w, h) = (img.width(), img.height());
    // Keep the original JPEG data: no quality loss at all. Its EXIF and
    // XMP blocks go unless the person keeps location data, or the PDF would
    // carry the photo's GPS position. Data that can't be cleaned is
    // re-encoded below instead.
    let passthrough = (job.from == Format::Jpeg
        && jpeg_passthrough_ok(&raw, &img)
        && !needs_rotation(&job.input))
    .then(|| {
        if job.options.keep_location {
            Some(raw.clone())
        } else {
            strip_jpeg_metadata(&raw)
        }
    })
    .flatten();
    let stream = if let Some(data) = passthrough {
        ImageStream {
            filter: "DCTDecode",
            data,
            gray: !img.color().has_color(),
        }
    } else if lossy_source(job.from) {
        let rgb = flatten(&img);
        let mut data = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, job.options.quality.jpeg())
            .write_image(&rgb, w, h, image::ExtendedColorType::Rgb8)
            .map_err(|_| WorkerError::Failed)?;
        ImageStream {
            filter: "DCTDecode",
            data,
            gray: false,
        }
    } else {
        let rgb = flatten(&img);
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(rgb.as_raw()).map_err(|_| WorkerError::Failed)?;
        let data = z.finish().map_err(|_| WorkerError::Failed)?;
        ImageStream {
            filter: "FlateDecode",
            data,
            gray: false,
        }
    };
    let pdf = single_image_pdf(w, h, &stream, &job.title);
    std::fs::write(job.result_file(), pdf).map_err(|_| WorkerError::Failed)?;
    super::ensure_output(&job.result_file())
}

/// True for baseline or progressive JPEGs in grey or YCbCr, with no
/// rotation needed, which PDF readers display exactly as stored.
fn jpeg_passthrough_ok(raw: &[u8], decoded: &DynamicImage) -> bool {
    let components = jpeg_components(raw);
    let (w, h) = jpeg_size(raw).unwrap_or((0, 0));
    matches!(components, Some(1 | 3)) && (w, h) == (decoded.width(), decoded.height())
}

/// Whether the file's EXIF data asks for it to be turned or flipped.
fn needs_rotation(input: &Path) -> bool {
    let decoder = ImageReader::open(input)
        .ok()
        .and_then(|r| r.with_guessed_format().ok())
        .and_then(|r| r.into_decoder().ok());
    match decoder {
        Some(mut d) => d
            .orientation()
            .map_or(true, |o| o != image::metadata::Orientation::NoTransforms),
        None => true,
    }
}

/// `raw` without its APP1 (EXIF, XMP) and APP13 (IPTC) segments, which
/// can hold location data. Colour (APP2 ICC, APP14 Adobe) and the picture
/// itself are kept byte for byte. `None` when the segments before the
/// picture data can't be followed: then nothing is known to be clean.
pub(crate) fn strip_jpeg_metadata(raw: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(raw.len());
    out.extend_from_slice(raw.get(..2).filter(|s| *s == [0xFF, 0xD8])?);
    let mut i = 2;
    loop {
        let (0xFF, marker) = (*raw.get(i)?, *raw.get(i + 1)?) else {
            return None;
        };
        match marker {
            // Fill byte.
            0xFF => i += 1,
            // Start of scan: the rest is the picture.
            0xDA => break,
            0xC0..=0xFE => {
                let len = raw.get(i + 2..i + 4)?;
                let len = usize::from(u16::from_be_bytes([*len.first()?, *len.get(1)?]));
                let end = i.checked_add(2 + len).filter(|_| len >= 2)?;
                let segment = raw.get(i..end)?;
                if !matches!(marker, 0xE1 | 0xED) {
                    out.extend_from_slice(segment);
                }
                i = end;
            }
            _ => return None,
        }
    }
    let rest = raw.get(i..)?;
    // In the picture data a 0xFF byte is followed by 0x00 (stuffing), a
    // restart marker or a real marker; progressive files carry several
    // scans with markers between them. An APP1/APP13 there would slip
    // through, so such a file is refused (and re-encoded) instead.
    if rest
        .windows(2)
        .any(|m| m == [0xFF, 0xE1] || m == [0xFF, 0xED])
    {
        return None;
    }
    out.extend_from_slice(rest);
    Some(out)
}

/// Reads the component count from the first SOF marker.
fn jpeg_components(raw: &[u8]) -> Option<u8> {
    sof(raw).and_then(|s| s.get(5).copied())
}

fn jpeg_size(raw: &[u8]) -> Option<(u32, u32)> {
    let s = sof(raw)?;
    let h = u32::from(u16::from_be_bytes([*s.get(1)?, *s.get(2)?]));
    let w = u32::from(u16::from_be_bytes([*s.get(3)?, *s.get(4)?]));
    Some((w, h))
}

/// Returns the SOF segment body (precision, height, width, components...).
fn sof(raw: &[u8]) -> Option<&[u8]> {
    let mut i = 2;
    while i + 4 <= raw.len() {
        if *raw.get(i)? != 0xFF {
            return None;
        }
        let marker = *raw.get(i + 1)?;
        let len = usize::from(u16::from_be_bytes([*raw.get(i + 2)?, *raw.get(i + 3)?]));
        if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            return raw.get(i + 4..i + 2 + len);
        }
        i += 2 + len;
    }
    None
}

struct ImageStream {
    filter: &'static str,
    data: Vec<u8>,
    gray: bool,
}

/// A4 in PDF points.
const A4: (f32, f32) = (595.276, 841.89);
const MARGIN: f32 = 36.0;
/// Never draw a pixel larger than at 96 dpi, so small pictures stay sharp.
const MAX_PT_PER_PX: f32 = 0.75;

/// Writes a minimal PDF with one A4 page (turned to match the picture) and
/// the picture centred inside the margins.
fn single_image_pdf(w: u32, h: u32, img: &ImageStream, title: &str) -> Vec<u8> {
    let (pw, ph) = if w > h { (A4.1, A4.0) } else { A4 };
    let scale = ((pw - 2.0 * MARGIN) / w as f32)
        .min((ph - 2.0 * MARGIN) / h as f32)
        .min(MAX_PT_PER_PX);
    let (dw, dh) = (w as f32 * scale, h as f32 * scale);
    let (x, y) = ((pw - dw) / 2.0, (ph - dh) / 2.0);
    let content = format!("q {dw:.3} 0 0 {dh:.3} {x:.3} {y:.3} cm /Im0 Do Q");
    let cs = if img.gray {
        "/DeviceGray"
    } else {
        "/DeviceRGB"
    };

    let mut out: Vec<u8> = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets = Vec::new();
    let mut obj = |out: &mut Vec<u8>, body: &[u8]| {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", offsets.len()).as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    };
    obj(&mut out, b"<< /Type /Catalog /Pages 2 0 R >>");
    obj(&mut out, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>");
    obj(
        &mut out,
        format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.3} {ph:.3}] \
             /Resources << /XObject << /Im0 4 0 R >> >> /Contents 5 0 R >>"
        )
        .as_bytes(),
    );
    let mut image_obj = format!(
        "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace {cs} \
         /BitsPerComponent 8 /Filter /{} /Length {} >>\nstream\n",
        img.filter,
        img.data.len()
    )
    .into_bytes();
    image_obj.extend_from_slice(&img.data);
    image_obj.extend_from_slice(b"\nendstream");
    obj(&mut out, &image_obj);
    obj(
        &mut out,
        format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        )
        .as_bytes(),
    );
    obj(
        &mut out,
        format!("<< /Title {} /Producer (Convertino) >>", pdf_text(title)).as_bytes(),
    );

    let xref = out.len();
    out.extend_from_slice(
        format!("xref\n0 {}\n0000000000 65535 f \n", offsets.len() + 1).as_bytes(),
    );
    for o in &offsets {
        out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info 6 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            offsets.len() + 1
        )
        .as_bytes(),
    );
    out
}

/// A PDF text string in UTF-16BE hex form, safe for any characters.
fn pdf_text(s: &str) -> String {
    let mut hex = String::from("<FEFF");
    for unit in s.encode_utf16() {
        hex.push_str(&format!("{unit:04X}"));
    }
    hex.push('>');
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatten_puts_transparent_pixels_on_white() {
        let mut rgba = image::RgbaImage::new(2, 1);
        rgba.put_pixel(0, 0, image::Rgba([0, 0, 0, 0]));
        rgba.put_pixel(1, 0, image::Rgba([10, 20, 30, 255]));
        let flat = flatten(&DynamicImage::ImageRgba8(rgba));
        assert_eq!(flat.get_pixel(0, 0).0, [255, 255, 255]);
        assert_eq!(flat.get_pixel(1, 0).0, [10, 20, 30]);
    }

    #[test]
    fn pdf_text_is_hex_utf16() {
        assert_eq!(pdf_text("é)"), "<FEFF00E90029>");
    }

    #[test]
    fn pdf_structure_is_consistent() {
        let img = ImageStream {
            filter: "FlateDecode",
            data: vec![1, 2, 3],
            gray: false,
        };
        let pdf = single_image_pdf(800, 600, &img, "T");
        let s = String::from_utf8_lossy(&pdf);
        assert!(s.starts_with("%PDF-1.7"));
        assert!(
            s.contains("/MediaBox [0 0 841.890 595.276]"),
            "landscape for wide pictures"
        );
        let xref: usize = s
            .rsplit("startxref\n")
            .next()
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(&pdf[xref..xref + 4], b"xref");
        // Each xref entry points at "N 0 obj".
        let table = std::str::from_utf8(&pdf[xref..]).unwrap();
        for (i, line) in table.lines().skip(3).take(6).enumerate() {
            let off: usize = line[..10].parse().unwrap();
            assert!(pdf[off..].starts_with(format!("{} 0 obj", i + 1).as_bytes()));
        }
    }

    #[test]
    fn jpeg_sof_parsing() {
        let mut buf = Vec::new();
        let img = RgbImage::from_pixel(7, 5, image::Rgb([1, 2, 3]));
        image::codecs::jpeg::JpegEncoder::new(&mut buf)
            .write_image(&img, 7, 5, image::ExtendedColorType::Rgb8)
            .unwrap();
        assert_eq!(jpeg_components(&buf), Some(3));
        assert_eq!(jpeg_size(&buf), Some((7, 5)));
        assert_eq!(jpeg_components(b"\xFF\xD8garbage"), None);
    }

    /// A little-endian EXIF block: orientation 6 (turned right) and a GPS
    /// folder holding "N" for the latitude reference.
    fn exif_with_gps() -> Vec<u8> {
        let mut t = b"II*\0".to_vec();
        t.extend_from_slice(&8u32.to_le_bytes());
        // IFD0 at 8: two entries.
        t.extend_from_slice(&2u16.to_le_bytes());
        t.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation
        t.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&[6, 0, 0, 0]);
        t.extend_from_slice(&0x8825u16.to_le_bytes()); // GPS IFD pointer
        t.extend_from_slice(&4u16.to_le_bytes()); // LONG
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&38u32.to_le_bytes());
        t.extend_from_slice(&0u32.to_le_bytes()); // no next IFD
        // GPS IFD at 38: GPSLatitudeRef = "N".
        t.extend_from_slice(&1u16.to_le_bytes());
        t.extend_from_slice(&0x0001u16.to_le_bytes());
        t.extend_from_slice(&2u16.to_le_bytes()); // ASCII
        t.extend_from_slice(&2u32.to_le_bytes());
        t.extend_from_slice(&[b'N', 0, 0, 0]);
        t.extend_from_slice(&0u32.to_le_bytes());
        t
    }

    /// A 4x2 JPEG photo carrying [`exif_with_gps`].
    fn photo(dir: &Path) -> std::path::PathBuf {
        let img = image::RgbImage::from_fn(4, 2, |x, _| image::Rgb([x as u8 * 60, 90, 200]));
        let mut data = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 90);
        enc.set_exif_metadata(exif_with_gps()).unwrap();
        enc.write_image(img.as_raw(), 4, 2, image::ExtendedColorType::Rgb8)
            .unwrap();
        let p = dir.join("photo.jpg");
        std::fs::write(&p, data).unwrap();
        p
    }

    fn job(dir: &Path, input: &Path, to: Format, options: Options) -> Job {
        let out = tempfile::tempdir_in(dir).unwrap().keep();
        Job {
            from: Format::Jpeg,
            to,
            input: input.to_owned(),
            out_dir: out,
            title: "Photo".into(),
            options,
        }
    }

    struct Quiet;
    impl Reporter for Quiet {
        fn send(&mut self, _: crate::protocol::Message) {}
    }

    fn exif_of(path: &Path) -> Option<Vec<u8>> {
        let mut d = ImageReader::open(path)
            .unwrap()
            .with_guessed_format()
            .unwrap()
            .into_decoder()
            .unwrap();
        d.exif_metadata().unwrap()
    }

    fn holds_gps(exif: &[u8]) -> bool {
        exif.windows(2).any(|w| w == 0x8825u16.to_le_bytes())
    }

    #[test]
    fn location_is_removed_by_default_and_kept_on_request() {
        let d = tempfile::tempdir().unwrap();
        let src = photo(d.path());
        assert!(exif_of(&src).is_some_and(|e| holds_gps(&e)), "fixture");
        for to in [Format::Png, Format::Jpeg, Format::Webp] {
            let j = job(d.path(), &src, to, Options::default());
            convert(&j, &mut Quiet).unwrap();
            let out = j.result_file();
            assert_eq!(exif_of(&out), None, "{to:?}: no EXIF, so no location");
            // The pixels were turned upright (orientation 6 swaps the sides).
            assert_eq!(image::image_dimensions(&out).unwrap(), (2, 4), "{to:?}");

            let keep = Options {
                keep_location: true,
                ..Options::default()
            };
            let j = job(d.path(), &src, to, keep);
            convert(&j, &mut Quiet).unwrap();
            let out = j.result_file();
            let exif = exif_of(&out).expect("EXIF kept");
            assert!(holds_gps(&exif), "{to:?}: location kept");
            assert_eq!(
                image::metadata::Orientation::from_exif_chunk(&exif),
                Some(image::metadata::Orientation::NoTransforms),
                "{to:?}: upright pixels are not turned again"
            );
            assert_eq!(image::image_dimensions(&out).unwrap(), (2, 4), "{to:?}");
        }
    }

    #[test]
    fn webp_carries_exif_in_every_layout() {
        let exif = exif_with_gps();
        let read = |data: &[u8]| {
            let mut d = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(data)).unwrap();
            let exif = d.exif_metadata().unwrap();
            let img = DynamicImage::from_decoder(d).unwrap();
            (exif, (img.width(), img.height()))
        };
        // Lossless (VP8L), lossy (VP8), and lossy with alpha (VP8X + ALPH).
        let opaque = image::RgbaImage::from_pixel(5, 3, image::Rgba([10, 200, 30, 255]));
        let clear = image::RgbaImage::from_pixel(5, 3, image::Rgba([10, 200, 30, 90]));
        for (img, lossy) in [(&opaque, false), (&opaque, true), (&clear, true)] {
            let enc = webp::Encoder::from_rgba(img, 5, 3);
            let mem = if lossy {
                enc.encode(80.0)
            } else {
                enc.encode_lossless()
            };
            let alpha = img.pixels().any(|p| p.0[3] < 255);
            let with = webp_with_exif(&mem, (5, 3), alpha, &exif).unwrap();
            let (got, dims) = read(&with);
            assert_eq!(got.as_deref(), Some(exif.as_slice()), "lossy {lossy}");
            assert_eq!(dims, (5, 3));
        }
        assert_eq!(webp_with_exif(b"not webp", (1, 1), false, &exif), None);
    }

    #[test]
    fn jpeg_in_pdf_loses_its_location() {
        let d = tempfile::tempdir().unwrap();
        let src = photo(d.path());
        let raw = std::fs::read(&src).unwrap();
        let stripped = strip_jpeg_metadata(&raw).unwrap();
        assert!(!stripped.windows(6).any(|w| w == b"Exif\0\0"));
        assert!(stripped.len() < raw.len());
        // The picture itself is untouched.
        let a = image::load_from_memory(&raw).unwrap().to_rgb8();
        let b = image::load_from_memory(&stripped).unwrap().to_rgb8();
        assert_eq!(a, b);
        // Not a JPEG, or cut short: refused (the caller re-encodes), never
        // a panic, never a half-cleaned file.
        assert_eq!(strip_jpeg_metadata(b"abc"), None);
        for cut in [2, 3, 10, 30] {
            assert_eq!(strip_jpeg_metadata(&raw[..cut]), None, "{cut}");
        }
        // An EXIF block after the first scan (as between the scans of a
        // progressive JPEG) is caught too.
        let mut late = stripped.clone();
        let eoi = late.len() - 2;
        let mut app1 = vec![0xFF, 0xE1, 0x00, 0x0A];
        app1.extend_from_slice(b"Exif\0\0GP");
        late.splice(eoi..eoi, app1);
        assert_eq!(strip_jpeg_metadata(&late), None);
        let mut iptc = stripped.clone();
        iptc.splice(eoi..eoi, [0xFF, 0xED, 0x00, 0x04, 0x38, 0x42]);
        assert_eq!(strip_jpeg_metadata(&iptc), None);
        let mut bad_len = raw.clone();
        bad_len[4] = 0;
        bad_len[5] = 1;
        assert_eq!(strip_jpeg_metadata(&bad_len), None);
        // End to end: the PDF holds the photo without its GPS block, unless
        // the person keeps location data. (Orientation 6 means the photo is
        // re-encoded upright; use an upright copy to test the pass-through.)
        let upright = {
            let mut e = exif_with_gps();
            let _ = image::metadata::Orientation::remove_from_exif_chunk(&mut e);
            let img = image::RgbImage::from_fn(4, 2, |x, _| image::Rgb([x as u8 * 60, 90, 200]));
            let mut data = Vec::new();
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 90);
            enc.set_exif_metadata(e).unwrap();
            enc.write_image(img.as_raw(), 4, 2, image::ExtendedColorType::Rgb8)
                .unwrap();
            let p = d.path().join("upright.jpg");
            std::fs::write(&p, data).unwrap();
            p
        };
        let has_exif = |b: &[u8]| b.windows(6).any(|w| w == b"Exif\0\0");
        let j = job(d.path(), &upright, Format::Pdf, Options::default());
        to_pdf(&j, &mut Quiet).unwrap();
        assert!(!has_exif(&std::fs::read(j.result_file()).unwrap()));
        let keep = Options {
            keep_location: true,
            ..Options::default()
        };
        let j = job(d.path(), &upright, Format::Pdf, keep);
        to_pdf(&j, &mut Quiet).unwrap();
        assert!(has_exif(&std::fs::read(j.result_file()).unwrap()));
    }

    #[test]
    fn quality_changes_the_file() {
        use crate::options::Quality;
        let d = tempfile::tempdir().unwrap();
        let img = image::RgbImage::from_fn(96, 96, |x, y| {
            image::Rgb([
                (x * 7 % 251) as u8,
                (y * 13 % 241) as u8,
                ((x ^ y) * 3) as u8,
            ])
        });
        let png = d.path().join("noise.png");
        img.save(&png).unwrap();
        let size = |to, quality| {
            let mut j = job(
                d.path(),
                &png,
                to,
                Options {
                    quality,
                    keep_location: false,
                },
            );
            j.from = Format::Png;
            convert(&j, &mut Quiet).unwrap();
            std::fs::metadata(j.result_file()).unwrap().len()
        };
        // WebP from a lossless source is lossless unless smaller files are
        // asked for. A photo-like (noisy) picture shows the difference.
        let mut seed = 7u32;
        let photo = image::RgbImage::from_fn(96, 96, |x, y| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let n = (seed >> 27) as u8;
            image::Rgb([(x * 2) as u8 + n, (y * 2) as u8 + n, 120 + n])
        });
        let noisy = d.path().join("photo.png");
        photo.save(&noisy).unwrap();
        let webp = |quality| {
            let mut j = job(
                d.path(),
                &noisy,
                Format::Webp,
                Options {
                    quality,
                    keep_location: false,
                },
            );
            j.from = Format::Png;
            convert(&j, &mut Quiet).unwrap();
            std::fs::read(j.result_file()).unwrap()
        };
        let (s, b, x) = (
            webp(Quality::Smaller),
            webp(Quality::Balanced),
            webp(Quality::Best),
        );
        assert_eq!(b, x, "lossless at Balanced and Best");
        let lossless = |w: &[u8]| w.windows(4).any(|c| c == b"VP8L");
        assert!(lossless(&b) && !lossless(&s), "Smaller goes lossy");
        assert!(s.len() < b.len(), "{} < {}", s.len(), b.len());
        for to in [Format::Jpeg, Format::Avif] {
            let (s, b, x) = (
                size(to, Quality::Smaller),
                size(to, Quality::Balanced),
                size(to, Quality::Best),
            );
            assert!(s < b && b < x, "{to:?}: {s} < {b} < {x}");
        }
    }
}
