//! Shared helpers for the end-to-end tests: the engine and generated
//! sample files.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

pub mod docs;

use std::path::{Path, PathBuf};
use std::process::Command;

use convertino_core::{Engine, Format};

/// The engine under test. `CONVERTINO_SANDBOX=bwrap|landlock` forces a
/// backend for the whole run.
pub fn engine() -> Engine {
    Engine::new(worker())
}

/// The worker binary cargo built for these tests.
pub fn worker() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_convertino-worker"))
}

/// A committed sample file.
pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

/// Pages in a PDF, counted by hayro (the reader Convertino itself uses).
pub fn pdf_page_count(path: &Path) -> usize {
    hayro::hayro_syntax::Pdf::new(std::fs::read(path).unwrap())
        .map(|p| p.pages().len())
        .unwrap_or(0)
}

pub const MARKER: &str = "Hello Convertino";

pub fn sh(program: &str, args: &[&str]) {
    assert!(
        try_sh(program, args),
        "fixture step failed: {program} {args:?}"
    );
}

/// Runs a fixture step, reporting whether it worked.
pub fn try_sh(program: &str, args: &[&str]) -> bool {
    Command::new(program)
        .args(args)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Writes one sample file per source format into `dir`.
pub fn make_fixtures(dir: &Path) -> Vec<(Format, PathBuf)> {
    let p = |name: &str| dir.join(name);
    let s = |p: &Path| p.to_str().unwrap().to_owned();
    let mut out = Vec::new();

    // Pictures: a gradient with transparency.
    let img = image::RgbaImage::from_fn(96, 64, |x, y| {
        image::Rgba([
            (x * 2) as u8,
            (y * 3) as u8,
            128,
            if x < 8 { 0 } else { 255 },
        ])
    });
    let dynimg = image::DynamicImage::ImageRgba8(img);
    // An animated GIF: ten frames of 100 ms, one second in all.
    {
        let file = std::fs::File::create(p("anim.gif")).unwrap();
        let mut enc = image::codecs::gif::GifEncoder::new(file);
        enc.set_repeat(image::codecs::gif::Repeat::Infinite)
            .unwrap();
        for i in 0..10u8 {
            let frame = image::RgbaImage::from_pixel(32, 32, image::Rgba([i * 25, 80, 160, 255]));
            enc.encode_frame(image::Frame::from_parts(
                frame,
                0,
                0,
                image::Delay::from_numer_denom_ms(100, 1),
            ))
            .unwrap();
        }
    }
    out.push((Format::Gif, p("anim.gif")));
    for (f, name) in [
        (Format::Png, "picture.png"),
        (Format::Bmp, "picture.bmp"),
        (Format::Tiff, "picture.tiff"),
        (Format::Ico, "picture.ico"),
        (Format::Webp, "picture.webp"),
    ] {
        dynimg.save(p(name)).unwrap();
        out.push((f, p(name)));
    }
    image::DynamicImage::ImageRgb8(dynimg.to_rgb8())
        .save(p("photo.jpg"))
        .unwrap();
    out.push((Format::Jpeg, p("photo.jpg")));
    // HEIC and AVIF samples need libheif's encoder plugins (x265, aom),
    // which many systems lack; skip them with a note instead of failing.
    for (f, flag, name, plugin) in [
        (Format::Heic, "-q", "photo.heic", "libheif-plugin-x265"),
        (Format::Avif, "-A", "photo.avif", "libheif-plugin-aomenc"),
    ] {
        let args: Vec<String> = match flag {
            "-A" => vec!["-A".into(), s(&p("photo.jpg")), "-o".into(), s(&p(name))],
            _ => vec![
                "-q".into(),
                "80".into(),
                s(&p("photo.jpg")),
                "-o".into(),
                s(&p(name)),
            ],
        };
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        if try_sh("heif-enc", &args) {
            out.push((f, p(name)));
        } else {
            eprintln!("SKIPPED: no {f:?} sample: heif-enc can't encode it (install {plugin})");
        }
    }
    std::fs::write(
        p("drawing.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#3584e4"/><image href="/etc/passwd" width="1" height="1"/></svg>"##,
    )
    .unwrap();
    out.push((Format::Svg, p("drawing.svg")));
    // JPEG XL: a lossless bare codestream (made with cjxl, kept as a fixture).
    std::fs::copy(fixture("picture.jxl"), p("picture.jxl")).unwrap();
    out.push((Format::Jxl, p("picture.jxl")));

    // Media: one second of colour bars and a tone.
    let ff = |args: &[&str], name: &str| {
        let mut a = vec!["-loglevel", "error", "-y"];
        a.extend_from_slice(args);
        let path = s(&p(name));
        a.push(&path);
        sh("ffmpeg", &a);
    };
    let av = [
        "-f",
        "lavfi",
        "-i",
        "testsrc=size=160x120:rate=15",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440",
        "-t",
        "1",
    ];
    let tone = [
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=44100",
        "-t",
        "1",
    ];
    for (f, name, extra) in [
        (
            Format::Mp4,
            "clip.mp4",
            &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"][..],
        ),
        (
            Format::Webm,
            "clip.webm",
            &[
                "-c:v",
                "libvpx-vp9",
                "-deadline",
                "realtime",
                "-c:a",
                "libopus",
            ][..],
        ),
        (
            Format::Mkv,
            "clip.mkv",
            &["-c:v", "libx264", "-c:a", "flac"][..],
        ),
        (
            Format::Mov,
            "clip.mov",
            &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"][..],
        ),
        (
            Format::Avi,
            "clip.avi",
            &["-c:v", "mpeg4", "-c:a", "mp3"][..],
        ),
        (
            Format::Wmv,
            "clip.wmv",
            &["-c:v", "wmv2", "-c:a", "wmav2"][..],
        ),
        (
            Format::Mpeg,
            "clip.mpg",
            &["-c:v", "mpeg2video", "-c:a", "mp2"][..],
        ),
        (
            Format::Mts,
            "clip.m2ts",
            &[
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-f",
                "mpegts",
                "-mpegts_m2ts_mode",
                "1",
            ][..],
        ),
        (
            Format::ThreeGp,
            "clip.3gp",
            &["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"][..],
        ),
        (
            Format::Flv,
            "clip.flv",
            &["-c:v", "flv1", "-c:a", "libmp3lame", "-ar", "44100"][..],
        ),
    ] {
        let mut a = av.to_vec();
        a.extend_from_slice(extra);
        ff(&a, name);
        out.push((f, p(name)));
    }
    for (f, name) in [
        (Format::Mp3, "tone.mp3"),
        (Format::M4a, "tone.m4a"),
        (Format::Ogg, "tone.ogg"),
        (Format::Opus, "tone.opus"),
        (Format::Flac, "tone.flac"),
        (Format::Wav, "tone.wav"),
        (Format::Aiff, "tone.aiff"),
        (Format::Wma, "tone.wma"),
    ] {
        ff(&tone, name);
        out.push((f, p(name)));
    }

    // Documents.
    let md =
        format!("# {MARKER}\n\nZoë met **Łukasz** in Zürich.\n\n| a | b |\n|---|---|\n| 1 | 2 |\n");
    std::fs::write(p("notes.md"), &md).unwrap();
    out.push((Format::Markdown, p("notes.md")));
    std::fs::write(p("page.html"), format!("<!DOCTYPE html><html><head><title>t</title></head><body><h1>{MARKER}</h1><p>Zoë</p></body></html>")).unwrap();
    out.push((Format::Html, p("page.html")));
    std::fs::write(p("plain.txt"), format!("{MARKER}\nZoë\n")).unwrap();
    out.push((Format::Txt, p("plain.txt")));
    std::fs::write(p("book.epub"), epub(&md)).unwrap();
    out.push((Format::Epub, p("book.epub")));
    // Word, Writer and PDF files, kept as small fixtures so the tests do not
    // need any office program to build them.
    for name in ["report.docx", "report.odt", "report.pdf"] {
        std::fs::copy(fixture(name), p(name)).unwrap();
    }
    out.push((Format::Docx, p("report.docx")));
    out.push((Format::Odt, p("report.odt")));
    out.push((Format::Pdf, p("report.pdf")));

    // Tables: unicode, a quoted comma, a leading-zero code, two sheets in the workbook.
    std::fs::write(
        p("people.csv"),
        "name,city,code,amount\nZoë,\"Paris, FR\",007,12.5\nBob,Łódź,42,3\n",
    )
    .unwrap();
    out.push((Format::Csv, p("people.csv")));
    let mut wb = rust_xlsxwriter::Workbook::new();
    let ws = wb.add_worksheet().set_name("People").unwrap();
    ws.write_string(0, 0, "name").unwrap();
    ws.write_string(0, 1, "amount").unwrap();
    ws.write_string(1, 0, "Zoë").unwrap();
    ws.write_number(1, 1, 12.5).unwrap();
    let ws2 = wb.add_worksheet().set_name("Totals").unwrap();
    ws2.write_string(0, 0, "total").unwrap();
    ws2.write_number(1, 0, 12.5).unwrap();
    wb.save(p("book.xlsx")).unwrap();
    out.push((Format::Xlsx, p("book.xlsx")));
    for name in ["book.ods", "book.xls"] {
        std::fs::copy(fixture(name), p(name)).unwrap();
    }
    out.push((Format::Ods, p("book.ods")));
    out.push((Format::Xls, p("book.xls")));
    out
}

pub fn sample_png(dir: &Path, name: &str) -> PathBuf {
    let p = dir.join(name);
    image::RgbImage::from_pixel(10, 10, image::Rgb([200, 30, 30]))
        .save_with_format(&p, image::ImageFormat::Png)
        .unwrap();
    p
}

/// A one-chapter EPUB holding `markdown`'s first line as its heading.
pub fn epub(markdown: &str) -> Vec<u8> {
    use std::io::Write;
    let heading = markdown
        .lines()
        .next()
        .unwrap_or("")
        .trim_start_matches("# ");
    let mut buf = std::io::Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        z.start_file("mimetype", stored).unwrap();
        z.write_all(b"application/epub+zip").unwrap();
        let opt = zip::write::SimpleFileOptions::default();
        for (name, data) in [
            ("META-INF/container.xml", r#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#.to_owned()),
            ("OPS/book.opf", r#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0"><manifest><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c"/></spine></package>"#.to_owned()),
            ("OPS/c.xhtml", format!("<?xml version=\"1.0\"?><html xmlns=\"http://www.w3.org/1999/xhtml\"><body><h1>{heading}</h1><p>Zoë met Łukasz.</p></body></html>")),
        ] {
            z.start_file(name, opt).unwrap();
            z.write_all(data.as_bytes()).unwrap();
        }
        z.finish().unwrap();
    }
    buf.into_inner()
}
