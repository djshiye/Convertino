//! Picture conversions in Rust, plus picture-to-PDF.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, Limits, RgbImage};

use super::{Job, Reporter, WResult, run_tool, scratch};
use crate::format::Format;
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
    let (img, icc) = load(job.from, &job.input)?;
    rep.progress(0.5);
    let out = job.result_file();
    save(&img, icc.as_deref(), job.to, lossy_source(job.from), &out)?;
    super::ensure_output(&out)
}

/// Whether the source already threw detail away, so a lossy target is fine.
fn lossy_source(f: Format) -> bool {
    matches!(f, Format::Jpeg | Format::Heic | Format::Avif)
}

/// Largest picture accepted, in pixels (design spec section 11).
const MAX_PIXELS: u64 = 250_000_000;

/// A decoded picture and its colour profile, if it has one.
pub(crate) type Picture = (DynamicImage, Option<Vec<u8>>);

/// Decodes a picture, applying its EXIF orientation and keeping its colour
/// profile. HEIC and AVIF go through libheif; SVG is rendered with resvg.
/// Other metadata, including GPS location, is never copied to the output.
pub(crate) fn load(from: Format, input: &Path) -> WResult<Picture> {
    match from {
        Format::Heic | Format::Avif => load_heif(input),
        Format::Svg => load_svg(input).map(|i| (i, None)),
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
    let orientation = decoder.orientation().ok();
    let icc = decoder.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(decoder).map_err(map_image_err)?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Ok((img, icc))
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
    let orientation = decoder.orientation().ok();
    let icc = decoder.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(decoder).map_err(map_image_err)?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Ok((img, icc))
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

/// Encodes `img` as `to` at `out`.
pub(crate) fn save(
    img: &DynamicImage,
    icc: Option<&[u8]>,
    to: Format,
    lossy_ok: bool,
    out: &Path,
) -> WResult {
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
            img.write_with_encoder(enc).map_err(fail)?;
        }
        Format::Jpeg => {
            let rgb = flatten(img);
            let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, 92);
            if let Some(p) = icc {
                let _ = enc.set_icc_profile(p.to_vec());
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
            let mem = if lossy_ok {
                enc.encode(88.0)
            } else {
                enc.encode_lossless()
            };
            if mem.is_empty() {
                return Err(WorkerError::Failed);
            }
            w.write_all(&mem).map_err(fail)?;
        }
        Format::Avif => {
            let rgba = img.to_rgba8();
            image::codecs::avif::AvifEncoder::new_with_speed_quality(&mut w, 8, 82)
                .write_image(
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
    let (img, _) = load(job.from, &job.input)?;
    rep.progress(0.5);
    let (w, h) = (img.width(), img.height());
    let stream = if job.from == Format::Jpeg
        && jpeg_passthrough_ok(&raw, &img)
        && !needs_rotation(&job.input)
    {
        // Keep the original JPEG bytes: no quality loss at all.
        let gray = !img.color().has_color();
        ImageStream {
            filter: "DCTDecode",
            data: raw,
            gray,
        }
    } else if lossy_source(job.from) {
        let rgb = flatten(&img);
        let mut data = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 92)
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
}
