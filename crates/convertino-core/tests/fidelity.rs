//! Fidelity: what goes into a document conversion comes out.
//!
//! Runs the real worker on the assessor's fixtures (`fixtures/fidelity/`)
//! and our own (`fixtures/report.*`, `book.*`), then checks the output:
//! - pictures in = pictures out;
//! - every sheet with rows is a section of the PDF;
//! - footnote text is present;
//! - `pdftotext` finds at least 98% of the source's words;
//! - every PDF renders alike in Convertino's own renderer (hayro) and in
//!   Poppler (GNOME's viewer): ink coverage within 35%, and no word box
//!   taller than 3x the median line, which catches glyphs drawn at the
//!   wrong size (the round-3 CFF bug).
//!
//! Poppler's tools (`pdftotext`, `pdftoppm`) are required in CI and skipped
//! with a note elsewhere.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{fixture, worker};

fn fidelity(name: &str) -> PathBuf {
    fixture(&format!("fidelity/{name}"))
}

fn have(tool: &str) -> bool {
    Command::new(tool).arg("-v").output().is_ok()
}

/// Poppler is present, or the run is not in CI (then the check is skipped).
fn poppler() -> bool {
    if have("pdftoppm") && have("pdftotext") {
        return true;
    }
    assert!(
        std::env::var_os("CI").is_none(),
        "poppler-utils is required in CI for the fidelity checks"
    );
    eprintln!("note: poppler-utils missing, Poppler checks skipped");
    false
}

/// Runs the worker; returns the single result file or folder.
fn convert(from: &str, to: &str, input: &Path, dir: &Path) -> PathBuf {
    let out = dir.join(format!("{from}-{to}"));
    std::fs::create_dir_all(&out).unwrap();
    let st = Command::new(worker())
        .args(["convert", from, to])
        .arg(input)
        .arg(&out)
        .arg("fixture")
        .output()
        .unwrap();
    assert!(
        st.status.success(),
        "{from} → {to}: {}",
        String::from_utf8_lossy(&st.stdout)
    );
    let ext = if to == "markdown" { "md" } else { to };
    let file = out.join(format!("result.{ext}"));
    if file.exists() {
        file
    } else {
        out.join("result")
    }
}

fn zip_part(path: &Path, name: &str) -> String {
    let mut z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    let mut s = String::new();
    z.by_name(name).unwrap().read_to_string(&mut s).unwrap();
    s
}

fn zip_names(path: &Path) -> Vec<String> {
    let z = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).unwrap();
    z.file_names()
        .filter_map(Result::ok)
        .map(|n| n.into_owned())
        .collect()
}

/// Text of XML with the tags taken out, paragraphs on their own lines.
fn xml_text(xml: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    let mut tag = String::new();
    for c in xml.chars() {
        match c {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '>' => {
                in_tag = false;
                if tag.starts_with("/w:p")
                    || tag.starts_with("/text:p")
                    || tag.starts_with("/text:h")
                {
                    out.push('\n');
                } else if tag.starts_with("w:tab") || tag.starts_with("/w:tc") {
                    out.push(' ');
                }
            }
            c if in_tag => tag.push(c),
            c => out.push(c),
        }
    }
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#233;", "é")
}

/// Words: runs of letters and digits, lower-cased.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Share of the source's words (with repeats) found in the output.
fn recall(source: &str, output: &str) -> f64 {
    let mut have: HashMap<String, usize> = HashMap::new();
    for w in words(output) {
        *have.entry(w).or_default() += 1;
    }
    let src = words(source);
    let found = src
        .iter()
        .filter(|w| {
            have.get_mut(*w)
                .filter(|n| **n > 0)
                .map(|n| *n -= 1)
                .is_some()
        })
        .count();
    found as f64 / src.len().max(1) as f64
}

/// The words of Markdown a reader sees: link targets and code fence
/// languages are markup, not text.
fn markdown_words(md: &str) -> String {
    let mut out = String::new();
    for line in md.lines() {
        if line.trim_start().starts_with("```") {
            continue;
        }
        let mut rest = line;
        while let Some(at) = rest.find("](") {
            out.push_str(&rest[..at]);
            rest = rest[at + 2..].split_once(')').map_or("", |(_, r)| r);
        }
        out.push_str(rest);
        out.push('\n');
    }
    out
}

fn pdftotext(pdf: &Path) -> String {
    let o = Command::new("pdftotext")
        .arg(pdf)
        .arg("-")
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// Picture objects in a PDF (soft masks are not pictures of their own).
fn pdf_pictures(pdf: &Path) -> usize {
    let raw = std::fs::read(pdf).unwrap();
    let s = String::from_utf8_lossy(&raw);
    s.matches("/Subtype /Image").count() - s.matches("/SMask ").count()
}

/// Share of dark pixels in a PNG.
fn ink(png: &Path) -> f64 {
    let img = image::open(png).unwrap().to_luma8();
    let dark = img.pixels().filter(|p| p.0[0] < 128).count();
    dark as f64 / (img.width() * img.height()).max(1) as f64
}

/// Renders every page with hayro (through the worker) and Poppler, and
/// checks they agree; also checks no word box is outsized.
fn renders_alike(pdf: &Path, dir: &Path) {
    let pages = common::pdf_page_count(pdf);
    assert!(pages > 0, "{}", pdf.display());
    let ours = convert("pdf", "png", pdf, dir);
    let poppler_dir = dir.join("poppler");
    std::fs::create_dir_all(&poppler_dir).unwrap();
    let st = Command::new("pdftoppm")
        .args(["-png", "-r", "150"])
        .arg(pdf)
        .arg(poppler_dir.join("p"))
        .status()
        .unwrap();
    assert!(st.success());
    let mut theirs: Vec<PathBuf> = std::fs::read_dir(&poppler_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    theirs.sort();
    let mine: Vec<PathBuf> = if ours.is_dir() {
        let mut v: Vec<PathBuf> = std::fs::read_dir(&ours)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        v.sort();
        v
    } else {
        vec![ours]
    };
    assert_eq!(mine.len(), theirs.len(), "page counts differ");
    for (a, b) in mine.iter().zip(&theirs) {
        let (x, y) = (ink(a), ink(b));
        let ratio = (x.max(1e-6)) / (y.max(1e-6));
        assert!(
            (0.65..=1.35).contains(&ratio),
            "hayro and Poppler disagree on {}: ink {x:.4} vs {y:.4}",
            b.display()
        );
    }
    // Word boxes from Poppler: none taller than 3x the median.
    let o = Command::new("pdftotext")
        .arg("-bbox")
        .arg(pdf)
        .arg("-")
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&o.stdout);
    let mut heights: Vec<f64> = s
        .lines()
        .filter(|l| l.contains("<word"))
        .filter_map(|l| {
            let get = |k: &str| -> Option<f64> {
                let at = l.find(&format!("{k}=\""))? + k.len() + 2;
                l.get(at..)?.split('"').next()?.parse().ok()
            };
            Some(get("yMax")? - get("yMin")?)
        })
        .collect();
    heights.sort_by(f64::total_cmp);
    if let Some(median) = heights.get(heights.len() / 2).copied() {
        let max = heights.last().copied().unwrap_or(0.0);
        // Headings are up to ~2x body text; 3x means a glyph is wrong.
        assert!(
            max <= 3.0 * median,
            "outsized glyphs in {}: {max} vs median {median}",
            pdf.display()
        );
    }
}

#[test]
fn assessor_docx_keeps_pictures_notes_and_words() {
    let dir = tempfile::tempdir().unwrap();
    let src = fidelity("rich.docx");
    let doc_xml = zip_part(&src, "word/document.xml");
    let pictures_in = doc_xml.matches("<a:blip ").count();
    assert_eq!(pictures_in, 1);

    // PDF.
    let pdf = convert("docx", "pdf", &src, dir.path());
    assert_eq!(pdf_pictures(&pdf), pictures_in, "pictures in PDF");
    if poppler() {
        let text = pdftotext(&pdf);
        assert!(text.contains("The footnote text."), "{text}");
        let r = recall(&xml_text(&doc_xml), &text);
        assert!(r >= 0.98, "word recall {r:.3}\n{text}");
        renders_alike(&pdf, dir.path());
    }

    // ODT keeps the picture and the note.
    let odt = convert("docx", "odt", &src, dir.path());
    let pics = zip_names(&odt)
        .iter()
        .filter(|n| n.starts_with("Pictures/"))
        .count();
    assert_eq!(pics, pictures_in, "pictures in ODT");
    assert!(zip_part(&odt, "content.xml").contains("The footnote text."));

    // Markdown: a folder with the picture beside the text.
    let md = convert("docx", "markdown", &src, dir.path());
    assert!(md.is_dir(), "Markdown with a picture is a folder");
    let md_text = std::fs::read_to_string(md.join("fixture.md")).unwrap();
    let media: Vec<_> = std::fs::read_dir(md.join("fixture media"))
        .unwrap()
        .collect();
    assert_eq!(media.len(), pictures_in);
    for needle in [
        "`inline code`",
        "> A blockquote",
        "[^1]: The footnote text.",
        "](<fixture media/",
        "---: |",
    ] {
        assert!(md_text.contains(needle), "{needle} missing:\n{md_text}");
    }
}

#[test]
fn assessor_markdown_keeps_notes_and_words() {
    let dir = tempfile::tempdir().unwrap();
    let src = fidelity("rich.md");
    let source = std::fs::read_to_string(&src).unwrap();
    let pdf = convert("markdown", "pdf", &src, dir.path());
    if poppler() {
        let text = pdftotext(&pdf);
        assert!(text.contains("The footnote text."), "{text}");
        let r = recall(&markdown_words(&source), &text);
        assert!(r >= 0.98, "word recall {r:.3}\n{text}");
        renders_alike(&pdf, dir.path());
    }
    let docx = convert("markdown", "docx", &src, dir.path());
    assert!(zip_part(&docx, "word/footnotes.xml").contains("The footnote text."));
}

#[test]
fn every_sheet_is_in_the_pdf() {
    use calamine::Reader;
    let dir = tempfile::tempdir().unwrap();
    for name in ["fidelity/book.xlsx", "book.ods", "book.xls"] {
        let src = fixture(name);
        let ext = src.extension().unwrap().to_str().unwrap().to_owned();
        let mut wb = calamine::open_workbook_auto(&src).unwrap();
        let used: Vec<String> = wb
            .sheet_names()
            .into_iter()
            .filter(|s| wb.worksheet_range(s).is_ok_and(|r| !r.is_empty()))
            .collect();
        let pdf = convert(&ext, "pdf", &src, &dir.path().join(&ext));
        if !poppler() {
            continue;
        }
        let text = pdftotext(&pdf);
        if used.len() > 1 {
            for s in &used {
                assert!(text.contains(s.as_str()), "{name}: sheet {s} missing");
            }
        }
        renders_alike(&pdf, &dir.path().join(format!("{ext}-render")));
    }
    // The assessor's second sheet, and no blank formula column.
    if poppler() {
        let text = pdftotext(&dir.path().join("xlsx/xlsx-pdf/result.pdf"));
        assert!(text.contains("Second sheet"), "{text}");
        assert!(text.contains("29.97"), "formula totals missing:\n{text}");
    }
}

#[test]
fn our_documents_keep_their_words() {
    if !poppler() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    for (name, part) in [
        ("report.docx", "word/document.xml"),
        ("report.odt", "content.xml"),
    ] {
        let src = fixture(name);
        let from = src.extension().unwrap().to_str().unwrap().to_owned();
        let pdf = convert(&from, "pdf", &src, dir.path());
        let r = recall(&xml_text(&zip_part(&src, part)), &pdftotext(&pdf));
        assert!(r >= 0.98, "{name}: word recall {r:.3}");
        renders_alike(&pdf, &dir.path().join(format!("{from}-render")));
    }
}

/// Words of the first page with their box (xMin, yMin, xMax, yMax), in
/// points, from `pdftotext -bbox`.
fn word_boxes(pdf: &Path) -> Vec<(String, [f32; 4])> {
    let o = Command::new("pdftotext")
        .args(["-bbox", "-f", "1", "-l", "1"])
        .arg(pdf)
        .arg("-")
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&o.stdout).into_owned();
    s.lines()
        .filter(|l| l.contains("<word"))
        .map(|l| {
            let attr = |k: &str| -> f32 {
                let at = l.find(&format!("{k}=\"")).unwrap() + k.len() + 2;
                l[at..].split('"').next().unwrap().parse().unwrap()
            };
            let text = l.split('>').nth(1).unwrap().split('<').next().unwrap();
            (
                text.to_owned(),
                [attr("xMin"), attr("yMin"), attr("xMax"), attr("yMax")],
            )
        })
        .collect()
}

fn word<'a>(words: &'a [(String, [f32; 4])], text: &str) -> &'a [f32; 4] {
    &words
        .iter()
        .find(|(t, _)| t == text)
        .unwrap_or_else(|| panic!("{text} not in {words:?}"))
        .1
}

/// x of the rightmost dark pixel (a table border) between two heights of
/// the first page, rendered at 72 dpi so pixels are points.
fn rightmost_ink(pdf: &Path, dir: &Path, y0: f32, y1: f32) -> f32 {
    std::fs::create_dir_all(dir).unwrap();
    let st = Command::new("pdftoppm")
        .args(["-gray", "-r", "72", "-f", "1", "-l", "1"])
        .arg(pdf)
        .arg(dir.join("p"))
        .status()
        .unwrap();
    assert!(st.success());
    let pgm = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "pgm"))
        .unwrap();
    let data = std::fs::read(pgm).unwrap();
    // "P5\n<w> <h>\n255\n" and then one byte per pixel.
    let mut at = 0;
    let mut fields = Vec::new();
    while fields.len() < 4 {
        while data[at].is_ascii_whitespace() {
            at += 1;
        }
        let start = at;
        while !data[at].is_ascii_whitespace() {
            at += 1;
        }
        fields.push(String::from_utf8_lossy(&data[start..at]).into_owned());
    }
    at += 1;
    let (w, h): (usize, usize) = (fields[1].parse().unwrap(), fields[2].parse().unwrap());
    let px = &data[at..];
    let mut best = 0.0f32;
    for y in (y0.floor().max(0.0) as usize)..(y1.ceil() as usize).min(h) {
        for x in 0..w {
            if px[y * w + x] < 200 {
                best = best.max(x as f32);
            }
        }
    }
    best
}

#[test]
fn merged_cells_span_in_the_output() {
    if !poppler() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();

    // lo.docx: "Merged A+B" (gridSpan 2) over a "C" column; the next rows
    // have three cells, 1 2 3. C sits over 3, not over 2, and there is no
    // fourth, empty column.
    let pdf = convert("docx", "pdf", &fidelity("lo.docx"), dir.path());
    let w = word_boxes(&pdf);
    let (merged, ab) = (word(&w, "Merged"), word(&w, "A+B"));
    let c = w
        .iter()
        .find(|(t, b)| t == "C" && (b[1] - merged[1]).abs() < 1.0)
        .map(|(_, b)| b)
        .unwrap_or_else(|| panic!("C in the header row: {w:?}"));
    let below = |t: &str| {
        w.iter()
            .filter(|(s, b)| s == t && b[1] > merged[3] && b[1] < merged[3] + 60.0)
            .map(|(_, b)| *b)
            .next()
            .unwrap_or_else(|| panic!("{t} below the header in {w:?}"))
    };
    let (one, two, three) = (below("1"), below("2"), below("3"));
    // The merged text starts over column 1 and runs over to column 2's area.
    assert!((merged[0] - one[0]).abs() < 8.0, "{w:?}");
    assert!(ab[2] > one[2] && c[0] > ab[2], "{w:?}");
    // C is over column 3 (both are left aligned there).
    assert!(
        (c[0] - three[0]).abs() < 1.0,
        "C over 2 instead of 3: {w:?}"
    );
    assert!(c[0] > two[2], "{w:?}");

    // book.xlsx: G1:H1 holds "Merged header", on one line, and the table
    // ends right after it: the merged cell is not a narrow column with an
    // empty one beside it.
    let pdf = convert("xlsx", "pdf", &fidelity("book.xlsx"), dir.path());
    let w = word_boxes(&pdf);
    let (m, h) = (word(&w, "Merged"), word(&w, "header"));
    assert!((m[1] - h[1]).abs() < 1.0, "split over two lines: {w:?}");
    let edge = rightmost_ink(&pdf, &dir.path().join("xlsx-pgm"), m[1], m[3]);
    assert!(
        edge - h[2] < 10.0,
        "empty column after the merged cell: text ends {} border at {edge}",
        h[2]
    );
}

#[test]
fn page_breaks_are_honoured() {
    let dir = tempfile::tempdir().unwrap();
    let src = fidelity("lo.docx");
    // One explicit break (and no hint-only `lastRenderedPageBreak`): two pages.
    let xml = zip_part(&src, "word/document.xml");
    let breaks = xml.matches("<w:br w:type=\"page\"/>").count();
    assert_eq!(breaks, 1, "fixture changed");
    let pdf = convert("docx", "pdf", &src, dir.path());
    assert_eq!(common::pdf_page_count(&pdf), breaks + 1);
    if !poppler() {
        return;
    }
    let page = |n: &str| {
        let o = Command::new("pdftotext")
            .args(["-f", n, "-l", n])
            .arg(&pdf)
            .arg("-")
            .output()
            .unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    assert!(page("2").contains("Page two text"), "{}", page("2"));
    assert!(!page("1").contains("Page two text"), "{}", page("1"));
    assert!(page("1").contains("Para with"), "{}", page("1"));

    // The break survives DOCX → ODT → DOCX.
    let odt = convert("docx", "odt", &src, dir.path());
    let back = convert("odt", "docx", &odt, dir.path());
    assert!(zip_part(&back, "word/document.xml").contains("w:type=\"page\""));
}

#[test]
fn pdf_to_docx_keeps_pictures() {
    let dir = tempfile::tempdir().unwrap();
    let src = fidelity("rich.docx");
    let pdf = convert("docx", "pdf", &src, dir.path());
    let images = pdf_pictures(&pdf);
    assert!(images > 0);
    let docx = convert("pdf", "docx", &pdf, dir.path());
    let media = zip_names(&docx)
        .iter()
        .filter(|n| n.starts_with("word/media/"))
        .count();
    assert_eq!(media, images, "pictures in the PDF and in the DOCX");
}

/// A run of 8+ decimals after a digit: binary float noise like 0.30000000000000004.
fn float_noise(text: &str) -> Option<&str> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .find(|t| {
            t.split_once('.')
                .is_some_and(|(i, f)| !i.is_empty() && f.len() >= 8)
        })
}

#[test]
fn numbers_have_no_float_artefacts() {
    let dir = tempfile::tempdir().unwrap();
    for (from, name) in [("xlsx", "book.xlsx"), ("ods", "book.ods")] {
        let csv = convert(from, "csv", &fidelity(name), dir.path());
        let files: Vec<PathBuf> = if csv.is_dir() {
            std::fs::read_dir(&csv)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect()
        } else {
            vec![csv]
        };
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            assert_eq!(float_noise(&text), None, "{name} → CSV {f:?}");
        }
        if poppler() {
            let text = pdftotext(&convert(from, "pdf", &fidelity(name), dir.path()));
            assert_eq!(float_noise(&text), None, "{name} → PDF");
        }
    }
}
