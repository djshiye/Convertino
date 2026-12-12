//! Tests of line breaking, table sizing, page breaking and the PDF itself.

use std::process::Command;

use super::table::column_widths;
use super::text::{Glyph, NO_LINK, break_lines, min_width, natural_width};
use super::{layout, render, render_with};
use crate::format::Format;
use crate::protocol::WorkerError;
use crate::worker::doc::{Align, Block, Document, Inline, Picture, read, table_document};

fn glyph(adv: f32, brk: bool, space: bool) -> Glyph {
    Glyph {
        font: 0,
        gid: 1,
        adv,
        dx: 0.0,
        dy: 0.0,
        size: 10.0,
        link: NO_LINK,
        chars: ['x', '\0', '\0'],
        brk,
        space,
        hard: false,
    }
}

/// "aa bb cc" style text: words of `n` glyphs of width 10, spaces of 5.
fn words(spec: &[usize]) -> Vec<Glyph> {
    let mut out = Vec::new();
    for (i, n) in spec.iter().enumerate() {
        if i > 0 {
            out.push(glyph(5.0, false, true));
        }
        for k in 0..*n {
            out.push(glyph(10.0, k == 0 && i > 0, false));
        }
    }
    out
}

#[test]
fn lines_break_at_opportunities_and_drop_trailing_spaces() {
    let g = words(&[2, 2, 2]); // 20 + 5 + 20 + 5 + 20
    let lines = break_lines(&g, 50.0);
    assert_eq!(lines.len(), 2);
    assert_eq!((lines[0].start, lines[0].end), (0, 5));
    assert!((lines[0].width - 45.0).abs() < 0.01);
    assert_eq!(lines[1].start, 6);
    assert!(break_lines(&g, 1000.0).len() == 1);
}

#[test]
fn long_words_are_split_when_nothing_else_helps() {
    let g = words(&[10]);
    let lines = break_lines(&g, 35.0);
    assert_eq!(lines.len(), 4);
    assert!(lines.iter().all(|l| l.width <= 35.01));
    // Never an empty loop on a glyph wider than the line.
    assert_eq!(break_lines(&words(&[3]), 1.0).len(), 3);
}

#[test]
fn hard_breaks_end_lines_and_widths_are_measured() {
    let mut g = words(&[1]);
    let mut h = glyph(0.0, false, false);
    h.hard = true;
    g.push(h);
    g.extend(words(&[3]));
    let lines = break_lines(&g, 500.0);
    assert_eq!(lines.len(), 2);
    assert!((natural_width(&g) - 30.0).abs() < 0.01);
    assert!((min_width(&words(&[3, 1, 2])) - 30.0).abs() < 0.01);
}

#[test]
fn column_widths_fit_the_page() {
    // Everything fits: natural widths.
    let w = column_widths(&[50.0, 60.0], &[10.0, 10.0], 400.0);
    assert!((w[0] - 58.0).abs() < 0.01 && (w[1] - 68.0).abs() < 0.01);
    // Too wide: scaled down but never below the longest word.
    let w = column_widths(&[400.0, 100.0], &[40.0, 30.0], 300.0);
    assert!((w.iter().sum::<f32>() - 300.0).abs() < 0.1);
    assert!(w[0] >= 48.0 && w[1] >= 38.0);
    // Impossible: shrunk in proportion.
    let w = column_widths(&[400.0, 400.0], &[200.0, 200.0], 100.0);
    assert!((w.iter().sum::<f32>() - 100.0).abs() < 0.1);
}

fn para(t: &str) -> Block {
    Block::Paragraph(vec![Inline::Text(t.into())])
}

fn pdf_of(doc: &Document) -> Option<Vec<u8>> {
    match render(doc) {
        Ok(p) => Some(p),
        Err(e) => {
            assert_eq!(e, WorkerError::NoFonts);
            None
        }
    }
}

/// `/Count` of the page tree.
fn page_count(pdf: &[u8]) -> usize {
    let s = String::from_utf8_lossy(pdf);
    let at = s
        .find("/Type /Pages")
        .or_else(|| s.find("/Type/Pages"))
        .unwrap_or(0);
    let tail = s.get(at..).unwrap_or_default();
    let c = tail.find("/Count ").map_or(0, |i| i + 7);
    tail.get(c..)
        .unwrap_or_default()
        .split(|ch: char| !ch.is_ascii_digit())
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0)
}

fn have(tool: &str) -> bool {
    Command::new(tool).arg("-v").output().is_ok()
}

fn extract(pdf: &[u8]) -> Option<String> {
    if !have("pdftotext") {
        return None;
    }
    let dir = tempfile::tempdir().ok()?;
    let f = dir.path().join("t.pdf");
    std::fs::write(&f, pdf).ok()?;
    let out = Command::new("pdftotext").arg(&f).arg("-").output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn squash(s: &str) -> String {
    s.split_whitespace().collect::<String>()
}

/// Checks (when `pdftotext` exists) that every needle is in the text.
pub(crate) fn assert_text_extracts(pdf: &[u8], needles: &[&str]) {
    let Some(text) = extract(pdf) else { return };
    let text = squash(&text);
    for n in needles {
        assert!(text.contains(&squash(n)), "missing {n:?} in {text:?}");
    }
}

#[test]
fn a_short_document_is_one_numbered_page() {
    let d = Document {
        title: "t".into(),
        blocks: vec![para("Hello MARKER-ONE world")],
    };
    let Some(pdf) = pdf_of(&d) else { return };
    assert!(pdf.starts_with(b"%PDF-"));
    assert_eq!(page_count(&pdf), 1);
    assert_text_extracts(&pdf, &["Hello MARKER-ONE world", "1 / 1"]);
    let empty = Document::default();
    assert_eq!(
        page_count(&pdf_of(&empty).unwrap_or_default()),
        1.min(page_count(&pdf))
    );
}

#[test]
fn long_text_flows_onto_more_pages() {
    let blocks = (0..120)
        .map(|i| {
            para(&format!(
                "Paragraph {i} {}",
                "lorem ipsum dolor sit amet ".repeat(12)
            ))
        })
        .collect();
    let d = Document {
        title: "long".into(),
        blocks,
    };
    let Some(pdf) = pdf_of(&d) else { return };
    let n = page_count(&pdf);
    assert!((6..=14).contains(&n), "{n} pages");
    assert_text_extracts(&pdf, &["Paragraph 119", &format!("{n} / {n}")]);
}

#[test]
fn tables_repeat_the_header_and_go_wide() {
    let mut rows = vec![(0..8).map(|c| format!("Column{c}")).collect::<Vec<_>>()];
    for r in 0..150 {
        rows.push(
            (0..8)
                .map(|c| format!("value {r}-{c} with some words"))
                .collect(),
        );
    }
    let d = table_document("wide", rows);
    let Some(pdf) = pdf_of(&d) else { return };
    let s = String::from_utf8_lossy(&pdf);
    assert!(s.contains("841.89"), "landscape pages expected");
    let n = page_count(&pdf);
    assert!(n >= 3, "{n}");
    if let Some(text) = extract(&pdf) {
        assert_eq!(text.matches("Column7").count(), n, "header on every page");
        assert!(text.contains("value 149-7"));
    }
    // A narrow table stays portrait.
    let d = table_document(
        "narrow",
        vec![vec!["a".into(), "b".into()], vec!["1".into(), "2".into()]],
    );
    let Some(pdf) = pdf_of(&d) else { return };
    assert!(String::from_utf8_lossy(&pdf).contains("595.28 841.89"));
}

#[test]
fn a_row_taller_than_a_page_is_split_not_lost() {
    let big = "word ".repeat(4000);
    let d = table_document(
        "tall",
        vec![vec!["H".into(), "K".into()], vec![big, "ENDMARK".into()]],
    );
    let Some(pdf) = pdf_of(&d) else { return };
    assert!(page_count(&pdf) >= 2);
    assert_text_extracts(&pdf, &["ENDMARK"]);
}

#[test]
fn too_many_pages_is_an_error() {
    let d = Document {
        title: "huge".into(),
        blocks: vec![Block::CodeBlock("x\n".repeat(layout::MAX_PAGES * 70))],
    };
    match render(&d) {
        Err(e) => assert!(
            e == WorkerError::TooLarge || e == WorkerError::NoFonts,
            "{e:?}"
        ),
        Ok(_) => panic!("rendered"),
    }
}

#[test]
fn no_fonts_is_reported() {
    let d = Document::default();
    assert_eq!(
        render_with(&d, &["/nonexistent-fonts"]),
        Err(WorkerError::NoFonts)
    );
}

#[test]
fn odd_text_never_panics() {
    let t = "Привет Ελληνικά 日本語 العربية \u{200b}\u{0}\u{7}\t emoji \u{1f600} \u{301}e\u{301} fi ffi";
    let d = Document {
        title: "odd".into(),
        blocks: vec![
            para(t),
            Block::CodeBlock(t.into()),
            Block::Heading(9, vec![Inline::Text(t.into())]),
            Block::Table {
                header: vec![],
                rows: vec![vec![], vec![vec![Inline::Text(t.into())]]],
                align: vec![],
            },
            Block::List {
                ordered: true,
                items: vec![vec![], vec![para(t)]],
            },
            Block::Quote(vec![Block::Quote(vec![para(t)])]),
        ],
    };
    if let Some(pdf) = pdf_of(&d) {
        assert!(pdf.starts_with(b"%PDF-"));
    }
}

const RICH: &str = "# Convertino sample\n\nA paragraph with **bold**, *italic*, `inline code` and a [link](https://example.org/page). It runs long enough to wrap onto a second and a third line of the page, which shows how text is broken at word boundaries and justified to the left edge.\n\n## Lists\n\n- first bullet\n- second bullet\n  - nested bullet\n  - another nested one\n- third bullet\n\n1. one\n2. two\n3. three\n\n> A quotation with a rule on its left side, long enough to wrap onto another line so that the rule can be seen running along it.\n\n## Table\n\n| Name | Count | Notes |\n|------|-------|-------|\n| apples | 12 | crisp and sweet |\n| pears | 7 | soft |\n\n### Code\n\n```\nfn main() {\n    println!(\"hello\");\n}\n```\n\n---\n\nFinal paragraph MARKER-END.\n";

fn rich_doc() -> Document {
    read(Format::Markdown, RICH.as_bytes(), "rich").unwrap_or_default()
}

/// Renders page 1 with `pdftoppm` and checks it is not blank.
fn assert_renders(pdf: &[u8], marker: &str) {
    assert_text_extracts(pdf, &[marker]);
    if !have("pdftoppm") {
        return;
    }
    let Ok(dir) = tempfile::tempdir() else { return };
    let f = dir.path().join("t.pdf");
    let _ = std::fs::write(&f, pdf);
    let prefix = dir.path().join("p");
    let ok = Command::new("pdftoppm")
        .args(["-png", "-r", "60", "-f", "1", "-l", "1"])
        .arg(&f)
        .arg(&prefix)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "pdftoppm failed");
    let png = std::fs::read_dir(dir.path())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x == "png"));
    let img = image::open(png.unwrap_or_default()).map(|i| i.to_luma8());
    let img = img.unwrap_or_else(|_| image::GrayImage::new(1, 1));
    let dark = img.pixels().filter(|p| p.0[0] < 128).count();
    assert!(dark > 200, "page looks blank ({dark} dark pixels)");
}

#[test]
fn rich_markdown_renders_and_extracts() {
    let Some(pdf) = pdf_of(&rich_doc()) else {
        return;
    };
    assert_renders(&pdf, "Final paragraph MARKER-END.");
    assert_text_extracts(
        &pdf,
        &[
            "Convertino sample",
            "nested bullet",
            "crisp and sweet",
            "println",
        ],
    );
    // The link is a real annotation.
    assert!(String::from_utf8_lossy(&pdf).contains("https://example.org/page"));
}

/// Writes sample PDFs for review: `CONVERTINO_SAMPLES=<dir> cargo test ... -- --ignored`.
#[test]
#[ignore = "writes files for review"]
fn write_samples() {
    let Some(dir) = std::env::var_os("CONVERTINO_SAMPLES") else {
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let long: String = (0..60)
        .map(|i| {
            format!(
                "## Section {i}\n\n{}\n\n",
                "The quick brown fox jumps over the lazy dog. ".repeat(14)
            )
        })
        .collect();
    let mut rows = vec![(1..=8).map(|c| format!("Column {c}")).collect::<Vec<_>>()];
    for r in 0..40 {
        rows.push((1..=8).map(|c| format!("row {r} cell {c} text")).collect());
    }
    let docs = [
        ("rich-markdown", rich_doc()),
        (
            "ten-pages",
            read(Format::Markdown, long.as_bytes(), "ten").unwrap_or_default(),
        ),
        ("wide-table", table_document("wide", rows)),
    ];
    for (name, d) in docs {
        if let Some(pdf) = pdf_of(&d) {
            let f = dir.join(format!("{name}.pdf"));
            let _ = std::fs::write(&f, &pdf);
            let _ = Command::new("pdftoppm")
                .args(["-png", "-r", "80", "-f", "1", "-l", "1", "-singlefile"])
                .arg(&f)
                .arg(dir.join(name))
                .status();
        }
    }
}

// ---- pictures ----

fn png_bytes(w: u32, h: u32, alpha: bool) -> Vec<u8> {
    let img = ::image::RgbaImage::from_fn(w, h, |x, y| {
        ::image::Rgba([
            (x * 3) as u8,
            (y * 3) as u8,
            150,
            if alpha && x < 5 { 30 } else { 255 },
        ])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    ::image::DynamicImage::from(img)
        .write_to(&mut out, ::image::ImageFormat::Png)
        .unwrap_or_default();
    out.into_inner()
}

fn jpeg_bytes(w: u32, h: u32) -> Vec<u8> {
    let img = ::image::RgbImage::from_fn(w, h, |x, y| {
        ::image::Rgb([(x * 3) as u8, 80, (y * 3) as u8])
    });
    let mut out = std::io::Cursor::new(Vec::new());
    ::image::DynamicImage::from(img)
        .write_to(&mut out, ::image::ImageFormat::Jpeg)
        .unwrap_or_default();
    out.into_inner()
}

fn count(pdf: &[u8], needle: &str) -> usize {
    String::from_utf8_lossy(pdf).matches(needle).count()
}

fn doc_of(pics: Vec<Picture>) -> Document {
    let mut blocks = vec![Block::Paragraph(vec![Inline::Text("Intro".into())])];
    blocks.extend(pics.into_iter().map(Block::Image));
    Document {
        title: "Pics".into(),
        blocks,
    }
}

#[test]
fn every_picture_is_one_image_object() {
    let shared = Picture::with_data("shared", png_bytes(40, 30, false), None);
    let doc = doc_of(vec![
        shared.clone(),
        Picture::with_data("photo", jpeg_bytes(64, 48), Some((200.0, 150.0))),
        Picture::with_data("other", png_bytes(20, 20, false), None),
        // The same bytes again are written once.
        shared,
    ]);
    let Some(pdf) = pdf_of(&doc) else { return };
    assert_eq!(count(&pdf, "/Subtype /Image"), 3);
    assert_eq!(count(&pdf, "/DCTDecode"), 1);
}

#[test]
fn transparent_pictures_get_a_soft_mask() {
    let doc = doc_of(vec![Picture::with_data("t", png_bytes(30, 30, true), None)]);
    let Some(pdf) = pdf_of(&doc) else { return };
    assert_eq!(count(&pdf, "/Subtype /Image"), 2);
    assert_eq!(count(&pdf, "/SMask"), 1);
}

#[test]
fn pictures_are_scaled_to_the_column_and_the_page() {
    let doc = doc_of(vec![
        // 2000 x 1000 px is far wider than the column.
        Picture::with_data("wide", png_bytes(2000, 1000, false), None),
        // Asks for a size taller than a page.
        Picture::with_data("tall", png_bytes(10, 10, false), Some((300.0, 3000.0))),
    ]);
    let Some(pdf) = pdf_of(&doc) else { return };
    assert_eq!(count(&pdf, "/Subtype /Image"), 2);
    assert!(page_count(&pdf) >= 2);
    // Every image is drawn inside the page.
    let s = String::from_utf8_lossy(&pdf);
    assert!(!s.contains("NaN"));
}

#[test]
fn undecodable_pictures_print_their_description() {
    let mut huge = png_bytes(4, 4, false);
    huge[16..20].copy_from_slice(&100_000u32.to_be_bytes());
    huge[20..24].copy_from_slice(&100_000u32.to_be_bytes());
    let whole = png_bytes(80, 80, false);
    let cut = whole.get(..whole.len() / 2).unwrap_or_default().to_vec();
    let doc = doc_of(vec![
        Picture::with_data("Huge picture", huge, None),
        Picture::with_data("Cut picture", cut, None),
        Picture::alt_only("Only words"),
    ]);
    let Some(pdf) = pdf_of(&doc) else { return };
    assert_eq!(count(&pdf, "/Subtype /Image"), 0);
    assert_text_extracts(&pdf, &["Huge picture", "Cut picture", "Only words"]);
}

#[test]
fn pictures_render_where_expected() {
    let doc = doc_of(vec![Picture::with_data(
        "red card",
        jpeg_bytes(120, 80),
        None,
    )]);
    let Some(pdf) = pdf_of(&doc) else { return };
    assert_renders(&pdf, "Intro");
    let dir = tempfile::tempdir().unwrap_or_else(|_| std::process::abort());
    let f = dir.path().join("t.pdf");
    let _ = std::fs::write(&f, &pdf);
    let list = Command::new("pdfimages").arg("-list").arg(&f).output();
    if let Ok(o) = list {
        let t = String::from_utf8_lossy(&o.stdout);
        // Header, rule and exactly one image row.
        assert_eq!(t.lines().count(), 3, "{t}");
        assert!(t.contains("120") && t.contains("80"), "{t}");
    }
}

fn text_cell(t: &str) -> Vec<Inline> {
    vec![Inline::Text(t.to_owned())]
}

/// Words with their right edge and text, from `pdftotext -bbox`.
fn word_edges(pdf: &[u8]) -> Option<Vec<(f32, String)>> {
    if !have("pdftotext") {
        return None;
    }
    let dir = tempfile::tempdir().ok()?;
    let f = dir.path().join("t.pdf");
    std::fs::write(&f, pdf).ok()?;
    let out = Command::new("pdftotext")
        .args(["-bbox"])
        .arg(&f)
        .arg("-")
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut words = Vec::new();
    for l in s.lines().filter(|l| l.contains("<word")) {
        let attr = |k: &str| -> Option<f32> {
            let at = l.find(&format!("{k}=\""))? + k.len() + 2;
            l.get(at..)?.split('"').next()?.parse().ok()
        };
        let text = l.split('>').nth(1)?.split('<').next()?.to_owned();
        words.push((attr("xMax")?, text));
    }
    Some(words)
}

#[test]
fn numeric_columns_are_right_aligned_in_the_pdf() {
    let doc = Document {
        title: "T".into(),
        blocks: vec![Block::Table {
            header: vec![text_cell("Region"), text_cell("Revenue")],
            rows: vec![
                vec![text_cell("EMEA"), text_cell("1,204,500")],
                vec![text_cell("Americas"), text_cell("77")],
                vec![text_cell("APAC"), text_cell("\u{2212}3")],
            ],
            align: Vec::new(),
        }],
    };
    let Some(pdf) = pdf_of(&doc) else { return };
    let Some(words) = word_edges(&pdf) else {
        return;
    };
    let edge = |w: &str| words.iter().find(|(_, t)| t == w).map(|(x, _)| *x).unwrap();
    let right = edge("1,204,500");
    assert!((edge("77") - right).abs() < 0.5, "{words:?}");
    assert!((edge("\u{2212}3") - right).abs() < 0.5, "{words:?}");
    // The header follows its column.
    assert!((edge("Revenue") - right).abs() < 0.5, "{words:?}");
}

#[test]
fn stated_alignment_beats_the_guess_in_the_pdf() {
    let doc = Document {
        title: "T".into(),
        blocks: vec![Block::Table {
            header: vec![text_cell("N")],
            rows: vec![vec![text_cell("1,204,500")], vec![text_cell("77")]],
            align: vec![Align::Left],
        }],
    };
    let Some(pdf) = pdf_of(&doc) else { return };
    let Some(words) = word_edges(&pdf) else {
        return;
    };
    let edge = |w: &str| words.iter().find(|(_, t)| t == w).map(|(x, _)| *x).unwrap();
    assert!(edge("1,204,500") - edge("77") > 20.0, "{words:?}");
}

#[test]
fn footnotes_become_a_notes_section() {
    let note = vec![para("The footnote text.")];
    let doc = Document {
        title: "T".into(),
        blocks: vec![
            Block::Paragraph(vec![
                Inline::Text("Body text".into()),
                Inline::Note(note.clone()),
                Inline::Text(" and more".into()),
                Inline::Note(vec![para("Second note.")]),
            ]),
            Block::Table {
                header: vec![vec![Inline::Text("H".into()), Inline::Note(note)]],
                rows: Vec::new(),
                align: Vec::new(),
            },
        ],
    };
    let Some(pdf) = pdf_of(&doc) else { return };
    assert_text_extracts(
        &pdf,
        &[
            "Notes",
            "The footnote text.",
            "Second note.",
            "Body text1 and more2",
        ],
    );
}
