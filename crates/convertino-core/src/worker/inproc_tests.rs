//! The worker's conversion code run directly (without a sandbox), so unit
//! tests and coverage see it. The end-to-end tests run the same code inside
//! the sandbox, where coverage can't be collected. Steps that need a tool
//! that isn't installed are skipped.

use std::path::{Path, PathBuf};

use super::*;
use crate::capability::Capability;
use crate::tools::find;

struct Quiet(Vec<f32>);
impl Reporter for Quiet {
    fn send(&mut self, m: Message) {
        if let Message::Progress(p) = m {
            self.0.push(p);
        }
    }
}

fn convert(dir: &Path, from: Format, to: Format, input: &Path) -> WResult<PathBuf> {
    let out = tempfile::Builder::new()
        .prefix(&format!("out-{}-{}-", from.id(), to.id()))
        .tempdir_in(dir)
        .map_err(|_| WorkerError::Failed)?
        .keep();
    let job = Job {
        from,
        to,
        input: input.to_owned(),
        out_dir: out,
        title: "Sample: \"one\"".into(),
    };
    run(&job, &mut Quiet(Vec::new()))?;
    let file = job.result_file();
    Ok(if file.exists() {
        file
    } else {
        job.result_dir()
    })
}

fn has(tools: &[Tool]) -> bool {
    tools.iter().all(|t| find(*t).is_some())
}

fn write(dir: &Path, name: &str, data: &[u8]) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, data).unwrap();
    p
}

#[test]
fn pictures_convert_to_every_target() {
    let d = tempfile::tempdir().unwrap();
    let png = d.path().join("in.png");
    ::image::RgbaImage::from_fn(40, 30, |x, y| {
        ::image::Rgba([x as u8 * 6, y as u8 * 8, 99, 200])
    })
    .save(&png)
    .unwrap();
    for to in [
        Format::Jpeg,
        Format::Webp,
        Format::Avif,
        Format::Gif,
        Format::Tiff,
        Format::Bmp,
        Format::Pdf,
    ] {
        let out = convert(d.path(), Format::Png, to, &png).unwrap();
        assert_eq!(crate::detect(&out).unwrap(), to, "{to:?}");
    }
    // JPEG to PDF keeps the JPEG data as it is.
    let jpg = convert(d.path(), Format::Png, Format::Jpeg, &png).unwrap();
    let pdf = convert(d.path(), Format::Jpeg, Format::Pdf, &jpg).unwrap();
    assert_eq!(crate::detect(&pdf).unwrap(), Format::Pdf);
    let svg = write(
        d.path(),
        "in.svg",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="8" height="4"><rect width="8" height="4" fill="red"/></svg>"#,
    );
    let out = convert(d.path(), Format::Svg, Format::Png, &svg).unwrap();
    assert_eq!(::image::open(out).unwrap().width(), 1024);
    let bad = write(d.path(), "bad.png", b"\x89PNG\r\n\x1a\nnope");
    assert_eq!(
        convert(d.path(), Format::Png, Format::Jpeg, &bad),
        Err(WorkerError::Damaged)
    );
    if has(&[Tool::HeifConvert]) {
        let heic = write(d.path(), "in.heic", &probe::sample(Capability::HeicDecode));
        let r = convert(d.path(), Format::Heic, Format::Png, &heic);
        assert!(r.is_ok() || r == Err(WorkerError::Damaged), "{r:?}");
    }
}

#[test]
fn tables_convert() {
    let d = tempfile::tempdir().unwrap();
    let csv = write(
        d.path(),
        "in.csv",
        "name;city;code\nZoë;\"Paris; FR\";007\nBob;Łódź;42\n".as_bytes(),
    );
    let xlsx = convert(d.path(), Format::Csv, Format::Xlsx, &csv).unwrap();
    assert_eq!(crate::detect(&xlsx).unwrap(), Format::Xlsx);
    let back = convert(d.path(), Format::Xlsx, Format::Csv, &xlsx).unwrap();
    let text = std::fs::read_to_string(back).unwrap();
    assert!(text.contains("Zoë") && text.contains("007"), "{text}");
    let mut wb = rust_xlsxwriter::Workbook::new();
    wb.add_worksheet()
        .set_name("A")
        .unwrap()
        .write_string(0, 0, "a")
        .unwrap();
    wb.add_worksheet()
        .set_name("B & C")
        .unwrap()
        .write_number(0, 0, 1.5)
        .unwrap();
    let two = d.path().join("two.xlsx");
    wb.save(&two).unwrap();
    let folder = convert(d.path(), Format::Xlsx, Format::Csv, &two).unwrap();
    assert!(folder.is_dir());
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 2);
    let latin1 = write(d.path(), "l1.csv", b"name\ncaf\xe9\n");
    let x = convert(d.path(), Format::Csv, Format::Xlsx, &latin1).unwrap();
    assert!(x.is_file());
}

#[test]
fn documents_convert() {
    if !has(&[Tool::Pandoc]) {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let md = write(d.path(), "in.md", b"# Hi\n\nZo\xc3\xab *there*.\n");
    for to in [Format::Docx, Format::Html, Format::Odt] {
        let out = convert(d.path(), Format::Markdown, to, &md).unwrap();
        assert!(out.is_file(), "{to:?}");
    }
    let docx = convert(d.path(), Format::Markdown, Format::Docx, &md).unwrap();
    let back = convert(d.path(), Format::Docx, Format::Markdown, &docx).unwrap();
    assert!(std::fs::read_to_string(back).unwrap().contains("Hi"));
    let broken = write(d.path(), "bad.docx", b"PK\x03\x04 broken");
    assert!(convert(d.path(), Format::Docx, Format::Markdown, &broken).is_err());
    if has(&[Tool::LibreOffice]) {
        let txt = write(d.path(), "in.txt", b"Hello\n");
        let pdf = convert(d.path(), Format::Txt, Format::Pdf, &txt).unwrap();
        assert_eq!(crate::detect(&pdf).unwrap(), Format::Pdf);
        let csv = write(d.path(), "t.csv", b"a,b\n1,2\n");
        let ods = convert(d.path(), Format::Csv, Format::Ods, &csv).unwrap();
        assert_eq!(crate::detect(&ods).unwrap(), Format::Ods);
        let pdf = convert(d.path(), Format::Markdown, Format::Pdf, &md).unwrap();
        assert!(pdf.is_file());
    }
}

#[test]
fn pdfs_convert() {
    if !has(&[Tool::Pdftoppm, Tool::Pdftohtml, Tool::Pandoc]) {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let pdf = write(d.path(), "in.pdf", &probe::pdf());
    for to in [Format::Png, Format::Jpeg, Format::Docx] {
        let out = convert(d.path(), Format::Pdf, to, &pdf).unwrap();
        assert_eq!(crate::detect(&out).unwrap(), to, "{to:?}");
    }
    let bad = write(d.path(), "bad.pdf", b"%PDF-1.4 nothing");
    assert_eq!(
        convert(d.path(), Format::Pdf, Format::Png, &bad),
        Err(WorkerError::Damaged)
    );
}

#[test]
fn media_converts() {
    if !has(&[Tool::Ffmpeg, Tool::Ffprobe]) {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let wav = write(d.path(), "in.wav", &probe::wav());
    let avi = write(
        d.path(),
        "in.avi",
        &probe::sample(Capability::Encode(Format::Mp4)),
    );
    for to in [Format::Flac, Format::M4a, Format::Mp3] {
        let out = convert(d.path(), Format::Wav, to, &wav).unwrap();
        assert_eq!(crate::detect(&out).unwrap(), to, "{to:?}");
    }
    for to in [Format::Mkv, Format::Gif, Format::Mp4] {
        let out = convert(d.path(), Format::Avi, to, &avi).unwrap();
        assert!(out.is_file(), "{to:?}");
    }
    assert_eq!(
        convert(
            d.path(),
            Format::Mp4,
            Format::Mp3,
            &write(d.path(), "x.mp4", b"junk")
        ),
        Err(WorkerError::Damaged)
    );
}

#[test]
fn thumbnails_of_media_and_pdf() {
    let d = tempfile::tempdir().unwrap();
    if has(&[Tool::Ffmpeg, Tool::Ffprobe]) {
        let avi = write(
            d.path(),
            "in.avi",
            &probe::sample(Capability::Encode(Format::Mp4)),
        );
        let t = thumbnail::thumbnail(Format::Avi, &avi).unwrap();
        assert_eq!(&t[..8], &[16, 0, 0, 0, 16, 0, 0, 0]);
        let wav = write(d.path(), "in.wav", &probe::wav());
        assert_eq!(
            thumbnail::thumbnail(Format::Wav, &wav),
            Err(WorkerError::Unsupported),
            "no cover art"
        );
        let junk = write(d.path(), "junk.mp4", b"\0\0\0\x18ftypisom junk");
        assert!(thumbnail::thumbnail(Format::Mp4, &junk).is_err());
    }
    if has(&[Tool::Pdftoppm]) {
        let pdf = write(d.path(), "in.pdf", &probe::pdf());
        let t = thumbnail::thumbnail(Format::Pdf, &pdf).unwrap();
        assert_eq!(
            &t[..8],
            &[0, 1, 0, 0, 0, 1, 0, 0],
            "256 × 256 for a square page"
        );
        let bad = write(d.path(), "bad.pdf", b"%PDF-1.4 nothing");
        assert!(thumbnail::thumbnail(Format::Pdf, &bad).is_err());
    }
}

#[test]
fn helpers() {
    let d = tempfile::tempdir().unwrap();
    let src = write(d.path(), "a", b"data");
    assert_eq!(move_file(&src, &d.path().join("b")), Ok(()));
    assert!(!src.exists());
    assert_eq!(
        move_file(&src, &d.path().join("c")),
        Err(WorkerError::Failed)
    );
    assert_eq!(ensure_output(&d.path().join("b")), Ok(()));
    assert!(scratch("x").is_ok());
    let job = Job {
        from: Format::Png,
        to: Format::Mp3,
        input: src,
        out_dir: d.path().into(),
        title: String::new(),
    };
    assert_eq!(
        run(&job, &mut Quiet(Vec::new())),
        Err(WorkerError::Unsupported)
    );
}
