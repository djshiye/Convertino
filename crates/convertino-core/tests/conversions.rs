//! End-to-end tests: real sample files, every conversion the menu offers,
//! run through the real sandbox, with each result opened and checked.
//!
//! Needs bubblewrap (or Landlock), FFmpeg, fonts and, optionally, libheif
//! tools (see README "Development"). Sample files are generated, except a
//! few small Word, Writer, PDF and sheet fixtures (`tests/fixtures`).

// Test code may panic on purpose: a panic is a failed test.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use common::{MARKER, engine, make_fixtures};
use convertino_core::{CancelToken, Family, Format, Request, detect};

fn tool_output(program: &str, args: &[&str]) -> String {
    let o = Command::new(program).args(args).output().unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn duration(path: &Path) -> f64 {
    tool_output(
        "ffprobe",
        &[
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "csv=p=0",
            path.to_str().unwrap(),
        ],
    )
    .trim()
    .parse()
    .unwrap_or(0.0)
}

fn stream_types(path: &Path) -> String {
    tool_output(
        "ffprobe",
        &[
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type",
            "-of",
            "csv=p=0",
            path.to_str().unwrap(),
        ],
    )
}

/// One part of a ZIP package as text.
fn zip_part(path: &Path, name: &str) -> Result<String, String> {
    use std::io::Read;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("not a zip: {e}"))?;
    let mut text = String::new();
    zip.by_name(name)
        .map_err(|e| format!("no {name}: {e}"))?
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    Ok(text)
}

/// The text of a DOCX or ODT: its main part with the markup removed.
fn office_text(to: Format, path: &Path) -> Result<String, String> {
    let part = if to == Format::Docx {
        "word/document.xml"
    } else {
        "content.xml"
    };
    let xml = zip_part(path, part)?;
    let mut out = String::new();
    let mut in_tag = false;
    for c in xml.chars() {
        match c {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    if to == Format::Odt {
        // The package must open as ODF: stored mimetype first.
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        if bytes.get(30..38) != Some(b"mimetype") {
            return Err("mimetype is not the first entry".into());
        }
    }
    Ok(out)
}

fn pdf_pages(path: &Path) -> usize {
    common::pdf_page_count(path)
}

/// The text of a PDF, read by Convertino itself (PDF to DOCX, in the sandbox).
fn pdf_text(path: &Path) -> Result<String, String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let out = engine()
        .convert(
            &Request {
                input: path.to_owned(),
                to: Format::Docx,
                folder: Some(dir.path().to_owned()),
                replace: false,
                options: Default::default(),
            },
            &mut |_| {},
            &CancelToken::new(),
        )
        .map_err(|e| format!("reading the PDF text: {e:?}"))?;
    office_text(Format::Docx, &out.output)
}

/// Opens one produced file and checks that it is a faithful `to` file.
fn check_file(from: Format, to: Format, path: &Path) -> Result<(), String> {
    let fail = |why: &str| Err(format!("{from:?} -> {to:?}: {why} ({})", path.display()));
    let detected = detect(path).map_err(|e| format!("{from:?} -> {to:?}: {e}"))?;
    let text_like = matches!(
        to,
        Format::Markdown | Format::Txt | Format::Html | Format::Csv
    );
    if !text_like && detected != to {
        return fail(&format!("detected as {detected:?}"));
    }
    let text = || std::fs::read_to_string(path).unwrap_or_default();
    let doc_source = matches!(
        from,
        Format::Markdown
            | Format::Html
            | Format::Txt
            | Format::Docx
            | Format::Odt
            | Format::Pdf
            | Format::Epub
    );
    match to.family() {
        Family::Image => {
            if !matches!(to, Format::Avif) {
                let img = image::open(path).map_err(|e| format!("{from:?} -> {to:?}: {e}"))?;
                if img.width() == 0 {
                    return fail("empty picture");
                }
            }
            if to == Format::Gif
                && from.family() == Family::Video
                && image::open(path).map(|i| i.width()).unwrap_or(0) != 160
            {
                return fail("gif has the wrong size");
            }
        }
        Family::Audio | Family::Video => {
            let d = duration(path);
            if !(0.6..1.6).contains(&d) {
                return fail(&format!("duration {d}"));
            }
            let types = stream_types(path);
            let want = if to.family() == Family::Video {
                "video"
            } else {
                "audio"
            };
            if !types.contains(want) {
                return fail(&format!("no {want} stream: {types}"));
            }
            if to.family() == Family::Video
                && from.family() == Family::Video
                && !types.contains("audio")
            {
                return fail("lost the sound");
            }
        }
        Family::Document => {
            if to == Format::Pdf {
                let head = std::fs::read(path).map_err(|e| e.to_string())?;
                if !head.starts_with(b"%PDF") || pdf_pages(path) < 1 {
                    return fail("not a PDF with at least one page");
                }
            }
            let content = match to {
                // A picture on a page has no text to read back.
                Format::Pdf if from.family() == Family::Image => String::new(),
                Format::Pdf => pdf_text(path)?,
                Format::Docx | Format::Odt => office_text(to, path)?,
                _ => text(),
            };
            if doc_source && !content.contains(MARKER) && !content.contains("Hello") {
                return fail("lost the text");
            }
            if from.family() == Family::Table && !content.contains("Zo") {
                return fail("lost the table");
            }
            if from.family() == Family::Image && to == Format::Pdf && pdf_pages(path) != 1 {
                return fail("not one page");
            }
        }
        Family::Table => {
            let content = match to {
                Format::Xlsx | Format::Ods => {
                    use calamine::Reader;
                    let mut wb = calamine::open_workbook_auto(path).map_err(|e| e.to_string())?;
                    let names = wb.sheet_names();
                    let mut all = String::new();
                    for n in names {
                        if let Ok(r) = wb.worksheet_range(&n) {
                            for row in r.rows() {
                                for c in row {
                                    all.push_str(&c.to_string());
                                    all.push('\t');
                                }
                            }
                        }
                    }
                    all
                }
                _ => text(),
            };
            if !content.contains("Zoë") {
                return fail(&format!("lost unicode text: {content:.200}"));
            }
            if from == Format::Csv && to == Format::Xlsx && !content.contains("007") {
                return fail("leading zeros were lost");
            }
        }
    }
    Ok(())
}

fn check_outcome(from: Format, to: Format, out: &Path, is_folder: bool) -> Result<(), String> {
    if !is_folder {
        return check_file(from, to, out);
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(out)
        .map_err(|e| e.to_string())?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(format!("{from:?} -> {to:?}: empty folder"));
    }
    // Every file must be a valid `to` file; the content check (such as the
    // sample text) must pass on at least one of them, since a second sheet or
    // page holds other content.
    let mut errors = Vec::new();
    for f in &files {
        detect(f).map_err(|e| format!("{from:?} -> {to:?}: {e} ({})", f.display()))?;
        if let Err(e) = check_file(from, to, f) {
            errors.push(e);
        }
    }
    if errors.len() == files.len() {
        Err(errors.join("; "))
    } else {
        Ok(())
    }
}

#[test]
fn every_offered_conversion_produces_a_valid_file() {
    let eng = engine();
    assert!(
        eng.sandbox_ready(),
        "a sandbox and the worker must be available"
    );
    let kind = eng.sandbox_kind().unwrap();
    // As the app does at start-up: check what the converters can really do,
    // so only working pairs are offered.
    let caps = eng.probe_capabilities();
    eprintln!(
        "backend: {kind:?}; failed checks: {:?}; skipped: {:?}",
        caps.failed, caps.skipped
    );
    assert!(caps.failed.is_empty(), "{:?}", caps.failed);
    let dir = tempfile::tempdir().unwrap();
    let fixtures = make_fixtures(dir.path());
    let covered: Vec<Format> = fixtures.iter().map(|(f, _)| *f).collect();
    for f in Format::ALL {
        if !eng.targets(*f).is_empty() && !covered.contains(f) {
            // Only HEIC and AVIF samples may be missing (no encoder plugin).
            assert!(
                matches!(f, Format::Heic | Format::Avif),
                "no sample file for {f:?}"
            );
        }
    }
    let mut jobs = Vec::new();
    for (from, path) in &fixtures {
        assert_eq!(detect(path).unwrap(), *from, "sample {path:?}");
        for t in eng.targets(*from) {
            assert!(
                t.missing.is_none(),
                "{from:?} -> {:?} needs {:?}",
                t.format,
                t.missing
            );
            jobs.push((*from, path.clone(), t.format));
        }
    }
    let total = jobs.len();
    let jobs = Arc::new(Mutex::new(jobs));
    let failures = Arc::new(Mutex::new(Vec::new()));
    let workers: Vec<_> = (0..std::thread::available_parallelism().map_or(4, |n| n.get()))
        .map(|i| {
            let (jobs, failures, eng) = (jobs.clone(), failures.clone(), eng.clone());
            let base = dir.path().join(format!("out-{i}"));
            std::thread::spawn(move || {
                loop {
                    let Some((from, input, to)) = jobs.lock().unwrap().pop() else {
                        break;
                    };
                    let folder = base.join(format!("{}-{}", from.id(), to.id()));
                    std::fs::create_dir_all(&folder).unwrap();
                    let req = Request {
                        input: input.clone(),
                        to,
                        folder: Some(folder),
                        replace: false,
                        options: Default::default(),
                    };
                    let mut last = 0.0f32;
                    let res = eng.convert(&req, &mut |p| last = p, &CancelToken::new());
                    let check = match res {
                        Ok(o) => {
                            assert_eq!(o.from, from);
                            assert!((last - 1.0).abs() < f32::EPSILON, "progress ends at 100%");
                            check_outcome(from, to, &o.output, o.is_folder)
                        }
                        Err(e) => Err(format!("{from:?} -> {to:?}: {e:?}")),
                    };
                    if let Err(e) = check {
                        failures.lock().unwrap().push(e);
                    }
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    let failures = failures.lock().unwrap();
    assert!(
        failures.is_empty(),
        "{} of {total} conversions failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    let expected = 150;
    assert!(total > expected, "expected the full matrix, got {total}");
    eprintln!("{total} conversions checked under {kind:?}");
}
