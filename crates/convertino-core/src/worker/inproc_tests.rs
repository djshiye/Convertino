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
        options: crate::options::Options::default(),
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
fn markdown_with_pictures_is_a_folder_with_a_media_folder() {
    let d = tempfile::tempdir().unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    ::image::DynamicImage::from(::image::RgbaImage::from_pixel(
        9,
        5,
        ::image::Rgba([9, 99, 9, 255]),
    ))
    .write_to(&mut png, ::image::ImageFormat::Png)
    .unwrap();
    let png = png.into_inner();
    let html = format!(
        "<h1>Hi</h1><p>text</p><img alt='Card' src='data:image/png;base64,{}'>",
        doc::base64_for_tests(&png)
    );
    let input = write(d.path(), "in.html", html.as_bytes());
    let out = convert(d.path(), Format::Html, Format::Markdown, &input).unwrap();
    assert!(out.is_dir(), "{out:?}");
    let stem = "Sample_ _one_";
    let md = std::fs::read_to_string(out.join(format!("{stem}.md"))).unwrap();
    assert!(
        md.contains(&format!("![Card](<{stem} media/image01.png>)")),
        "{md}"
    );
    let media = std::fs::read(out.join(format!("{stem} media")).join("image01.png")).unwrap();
    assert_eq!(media, png);
    // Without pictures it stays a single file.
    let plain = write(d.path(), "p.html", b"<p>just text</p>");
    assert!(
        convert(d.path(), Format::Html, Format::Markdown, &plain)
            .unwrap()
            .is_file()
    );
}

#[test]
fn documents_convert() {
    let d = tempfile::tempdir().unwrap();
    let md = write(d.path(), "in.md", b"# Hi\n\nZo\xc3\xab *there*.\n");
    for to in [Format::Docx, Format::Html, Format::Odt] {
        let out = convert(d.path(), Format::Markdown, to, &md).unwrap();
        assert!(out.is_file(), "{to:?}");
    }
    let docx = convert(d.path(), Format::Markdown, Format::Docx, &md).unwrap();
    let back = convert(d.path(), Format::Docx, Format::Markdown, &docx).unwrap();
    assert!(std::fs::read_to_string(back).unwrap().contains("# Hi"));
    let odt = convert(d.path(), Format::Docx, Format::Odt, &docx).unwrap();
    let back = convert(d.path(), Format::Odt, Format::Markdown, &odt).unwrap();
    assert!(
        std::fs::read_to_string(back)
            .unwrap()
            .contains("Zo\u{eb} *there*")
    );
    let broken = write(d.path(), "bad.docx", b"PK\x03\x04 broken");
    assert!(convert(d.path(), Format::Docx, Format::Markdown, &broken).is_err());
    // PDF output needs fonts; without any it says so.
    let txt = write(d.path(), "in.txt", b"Hello\n");
    match convert(d.path(), Format::Txt, Format::Pdf, &txt) {
        Ok(pdf) => assert_eq!(crate::detect(&pdf).unwrap(), Format::Pdf),
        Err(e) => assert_eq!(e, WorkerError::NoFonts),
    }
    let csv = write(d.path(), "t.csv", b"a,b\n1,2\n");
    let ods = convert(d.path(), Format::Csv, Format::Ods, &csv).unwrap();
    assert_eq!(crate::detect(&ods).unwrap(), Format::Ods);
    let back = convert(d.path(), Format::Ods, Format::Csv, &ods).unwrap();
    assert_eq!(std::fs::read_to_string(back).unwrap().trim(), "a,b\n1,2");
}

#[test]
fn pdfs_convert() {
    let d = tempfile::tempdir().unwrap();
    let pdf = write(d.path(), "in.pdf", &probe::pdf());
    for to in [Format::Png, Format::Jpeg, Format::Docx] {
        let out = convert(d.path(), Format::Pdf, to, &pdf).unwrap();
        assert_eq!(crate::detect(&out).unwrap(), to, "{to:?}");
    }
    let docx = convert(d.path(), Format::Pdf, Format::Docx, &pdf).unwrap();
    assert!(zip_text(&docx, "word/document.xml").contains("Hi"));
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

#[test]
fn helpers() {
    let d = tempfile::tempdir().unwrap();
    let src = write(d.path(), "a", b"data");
    assert_eq!(ensure_output(&src), Ok(()));
    assert_eq!(
        ensure_output(&d.path().join("missing")),
        Err(WorkerError::Failed)
    );
    assert!(scratch("x").is_ok());
    let job = Job {
        from: Format::Png,
        to: Format::Mp3,
        input: src,
        out_dir: d.path().into(),
        title: String::new(),
        options: crate::options::Options::default(),
    };
    assert_eq!(
        run(&job, &mut Quiet(Vec::new())),
        Err(WorkerError::Unsupported)
    );
}

/// Real Word and Writer files, and sheets in ODS and XLS.
const REPORT_DOCX: &[u8] = include_bytes!("../../tests/fixtures/report.docx");
const REPORT_ODT: &[u8] = include_bytes!("../../tests/fixtures/report.odt");
const BOOK_ODS: &[u8] = include_bytes!("../../tests/fixtures/book.ods");
const BOOK_XLS: &[u8] = include_bytes!("../../tests/fixtures/book.xls");

fn zip_text(path: &Path, part: &str) -> String {
    use std::io::Read;
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut s = String::new();
    z.by_name(part).unwrap().read_to_string(&mut s).unwrap();
    s
}

/// The Rust path offers and
/// produces every document and table pair.
#[test]
fn rust_path_converts_every_document_and_table_pair() {
    let d = tempfile::tempdir().unwrap();
    let marker = "Hello Convertino";
    let inputs: Vec<(Format, PathBuf)> = vec![
        (Format::Docx, write(d.path(), "r.docx", REPORT_DOCX)),
        (Format::Odt, write(d.path(), "r.odt", REPORT_ODT)),
        (
            Format::Markdown,
            write(d.path(), "r.md", format!("# {marker}\n\nZoë **bold** [l](https://x.org)\n\n- a\n- b\n\n| a | b |\n|---|---|\n| Zoë | 2 |\n").as_bytes()),
        ),
        (
            Format::Html,
            write(d.path(), "r.html", format!("<h1>{marker}</h1><p>Zoë</p><ul><li>a</ul>").as_bytes()),
        ),
        (Format::Txt, write(d.path(), "r.txt", format!("{marker}\nZoë\n").as_bytes())),
        (Format::Csv, write(d.path(), "r.csv", "name,amount\nZoë,12.5\nBob,3\n".as_bytes())),
        (Format::Ods, write(d.path(), "b.ods", BOOK_ODS)),
        (Format::Xls, write(d.path(), "b.xls", BOOK_XLS)),
    ];
    let mut checked = 0;
    for (from, input) in inputs {
        let all = crate::tools::ToolSet::with(&[]);
        for t in crate::plan::targets(from, &all) {
            assert_eq!(t.missing, None, "{from:?} -> {:?} needs nothing", t.format);
            let to = t.format;
            let out = tempfile::tempdir_in(d.path()).unwrap().keep();
            let job = Job {
                from,
                to,
                input: input.clone(),
                out_dir: out,
                title: "Sample".into(),
                options: crate::options::Options::default(),
            };
            let r = match crate::plan::recipe(from, to).unwrap() {
                Recipe::Document => document::convert(&job),
                Recipe::Table => table::convert(&job),
                _ => continue,
            };
            let file = job.result_file();
            if to == Format::Pdf && r == Err(WorkerError::NoFonts) {
                continue;
            }
            let pair = format!("{from:?} -> {to:?}");
            r.unwrap_or_else(|e| panic!("{pair}: {e:?}"));
            if file.is_file() {
                assert_eq!(crate::detect(&file).unwrap(), to, "{pair}");
            }
            let wants_marker = !matches!(from, Format::Csv | Format::Ods | Format::Xls);
            match to {
                Format::Docx => {
                    let x = zip_text(&file, "word/document.xml");
                    assert!(!wants_marker || x.contains(marker), "{pair}");
                }
                Format::Odt => {
                    let x = zip_text(&file, "content.xml");
                    assert!(!wants_marker || x.contains(marker), "{pair}");
                    let first = std::fs::read(&file).unwrap();
                    assert!(
                        first.get(30..38) == Some(b"mimetype"),
                        "{pair}: mimetype first"
                    );
                }
                Format::Pdf => {
                    let b = std::fs::read(&file).unwrap();
                    assert!(b.starts_with(b"%PDF") && b.len() > 1000, "{pair}");
                    let pdf = super::pdf::open(b).unwrap();
                    let doc = super::pdf_text::document(&pdf, "T", |_| {}).unwrap();
                    let text =
                        String::from_utf8(doc::write(Format::Markdown, &doc).unwrap()).unwrap();
                    assert!(text.contains("Zo"), "{pair}: {text}");
                    assert!(!wants_marker || text.contains(marker), "{pair}: {text}");
                }
                Format::Markdown | Format::Html => {
                    let s = std::fs::read_to_string(&file).unwrap();
                    assert!(s.contains(marker), "{pair}: {s}");
                }
                Format::Ods | Format::Xlsx => {
                    use calamine::Reader;
                    let mut wb = calamine::open_workbook_auto(&file).unwrap();
                    let name = wb.sheet_names().first().cloned().unwrap();
                    let range = wb.worksheet_range(&name).unwrap();
                    let all: String = range.rows().flatten().map(|c| c.to_string()).collect();
                    assert!(all.contains("Zoë"), "{pair}: {all}");
                }
                _ => {}
            }
            checked += 1;
        }
    }
    assert!(checked >= 28, "{checked}");
}
