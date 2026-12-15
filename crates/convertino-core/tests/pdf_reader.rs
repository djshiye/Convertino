//! PDF input, end to end through the sandbox: pages drawn as pictures, the
//! text read back as a Word document, protected and damaged files.
//!
//! The fixtures are small PDFs in `tests/fixtures`: `multipage.pdf` has four
//! A4 pages, each with a heading, three paragraphs, a marker word, a running
//! header and a page number; `locked.pdf` needs a password.

// Test code may panic on purpose: a panic is a failed test.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::io::Read;
use std::path::{Path, PathBuf};

use common::{engine, fixture, pdf_page_count};
use convertino_core::{CancelToken, ConvertError, Format, Outcome, Request};

fn convert(input: &Path, to: Format, folder: &Path) -> Result<Outcome, ConvertError> {
    engine().convert(
        &Request {
            input: input.to_owned(),
            to,
            folder: Some(folder.to_owned()),
            replace: false,
            options: Default::default(),
        },
        &mut |_| {},
        &CancelToken::new(),
    )
}

fn docx_xml(path: &Path) -> String {
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut xml = String::new();
    zip.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    xml
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

#[test]
fn every_page_becomes_a_picture_of_the_right_size() {
    let d = tempfile::tempdir().unwrap();
    let pdf = fixture("multipage.pdf");
    assert_eq!(pdf_page_count(&pdf), 4);
    for (to, ext) in [(Format::Png, "png"), (Format::Jpeg, "jpg")] {
        let out = convert(&pdf, to, d.path()).unwrap();
        assert!(out.is_folder, "several pages give a folder");
        let mut files: Vec<PathBuf> = std::fs::read_dir(&out.output)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        files.sort();
        assert_eq!(files.len(), 4, "{files:?}");
        for (i, f) in files.iter().enumerate() {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            assert!(
                name.ends_with(&format!("page 0{}.{ext}", i + 1)),
                "pages are numbered in order: {name}"
            );
            let img = image::open(f).unwrap().to_rgb8();
            // A4 at 150 dpi.
            assert!(
                (1238..=1242).contains(&img.width()) && (1751..=1755).contains(&img.height()),
                "{}x{}",
                img.width(),
                img.height()
            );
            let dark = img
                .pixels()
                .filter(|p| p.0.iter().all(|c| *c < 100))
                .count();
            let white = img
                .pixels()
                .filter(|p| p.0.iter().all(|c| *c > 240))
                .count();
            assert!(dark > 2000, "text was drawn: {dark} dark pixels");
            assert!(white > img.pixels().len() / 2, "on a white page");
        }
    }
}

#[test]
fn one_page_gives_one_file() {
    let d = tempfile::tempdir().unwrap();
    let out = convert(&fixture("report.pdf"), Format::Png, d.path()).unwrap();
    assert!(!out.is_folder);
    let img = image::open(&out.output).unwrap();
    assert!(img.width() > 1000);
}

#[test]
fn text_becomes_paragraphs_and_headings() {
    let d = tempfile::tempdir().unwrap();
    let out = convert(&fixture("multipage.pdf"), Format::Docx, d.path()).unwrap();
    let xml = docx_xml(&out.output);
    for page in 1..=4 {
        assert!(
            xml.contains(&format!("CONVERTINO-PDF-MARKER-P{page}")),
            "page {page} text is there"
        );
        assert!(xml.contains(&format!("Section {page} overview")));
    }
    // Wrapped lines are joined: the sentence is whole, in one paragraph.
    assert!(xml.contains("The quick brown fox jumps over the lazy dog while the committee"));
    assert!(xml.contains("café"), "accents survive");
    // One title and four section headings; twelve body paragraphs.
    let headings = count(&xml, "<w:pStyle w:val=\"Heading");
    assert_eq!(headings, 5, "{xml:.600}");
    let paragraphs = count(&xml, "<w:p>") + count(&xml, "<w:p ");
    assert_eq!(paragraphs, 5 + 12, "headings plus body");
    // Running header and page numbers are dropped.
    assert_eq!(count(&xml, "Convertino Fidelity Report"), 0);
    assert!(!xml.contains("Page 2"));
    // The title is the biggest heading.
    assert!(xml.contains("Heading1"));
}

#[test]
fn locked_pdfs_are_called_protected() {
    let d = tempfile::tempdir().unwrap();
    for to in [Format::Png, Format::Docx] {
        let err = convert(&fixture("locked.pdf"), to, d.path()).unwrap_err();
        assert_eq!(err, ConvertError::Protected, "{to:?}");
    }
}

#[test]
fn damaged_pdfs_are_refused_without_crashing() {
    let d = tempfile::tempdir().unwrap();
    let good = std::fs::read(fixture("multipage.pdf")).unwrap();
    let mut cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty header", b"%PDF-1.7\n".to_vec()),
        (
            "no pages",
            b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF"
                .to_vec(),
        ),
        (
            "noise",
            (0..4000u32).map(|i| (i * 31 % 251) as u8).collect(),
        ),
    ];
    // A page tree that points at itself, and half a file.
    cases.push((
        "loop",
        b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Kids [2 0 R] /Count 1 >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF".to_vec(),
    ));
    cases.push(("cut", good[..good.len() / 2].to_vec()));
    for (name, bytes) in cases {
        let p = d.path().join(format!("{}.pdf", name.replace(' ', "-")));
        std::fs::write(&p, bytes).unwrap();
        for to in [Format::Png, Format::Docx] {
            let r = convert(&p, to, d.path());
            // Anything readable may convert; anything else is "damaged".
            if let Err(e) = r {
                assert!(
                    matches!(
                        e,
                        ConvertError::Damaged(_)
                            | ConvertError::NoText
                            | ConvertError::UnknownFormat
                    ),
                    "{name} -> {to:?}: {e:?}"
                );
            }
        }
    }
}
