//! Tests of [`super`].

use super::*;
use crate::worker::doc::{Block, Inline};

const MULTI: &[u8] = include_bytes!("../../tests/fixtures/multipage.pdf");

fn texts(doc: &Document) -> Vec<(String, &'static str)> {
    doc.blocks
        .iter()
        .map(|b| match b {
            Block::Heading(_, i) | Block::Paragraph(i) => {
                let t = match i.first() {
                    Some(Inline::Text(t)) => t.clone(),
                    _ => String::new(),
                };
                (
                    t,
                    if matches!(b, Block::Heading(..)) {
                        "h"
                    } else {
                        "p"
                    },
                )
            }
            _ => (String::new(), "?"),
        })
        .collect()
}

#[test]
fn reading_order_paragraphs_and_headings() {
    let pdf = super::super::pdf::open(MULTI.to_vec()).unwrap();
    let doc = document(&pdf, "T", |_| {}).unwrap();
    let t = texts(&doc);
    assert_eq!(t.iter().filter(|(_, k)| *k == "h").count(), 5, "{t:#?}");
    assert_eq!(t.iter().filter(|(_, k)| *k == "p").count(), 12, "{t:#?}");
    assert_eq!(t[0], ("Fidelity Sample Report".to_owned(), "h"));
    assert_eq!(t[1], ("Section 1 overview".to_owned(), "h"));
    assert!(
        t[2].0
            .starts_with("CONVERTINO-PDF-MARKER-P1. The quick brown fox"),
        "{}",
        t[2].0
    );
    assert!(t[2].0.contains("some café style accents"), "{}", t[2].0);
    assert!(
        t.iter()
            .all(|(s, _)| !s.contains("Fidelity Report") && !s.starts_with("Page ")),
        "running header and page numbers are dropped"
    );
    // Markers come in page order.
    let marks: Vec<_> = t
        .iter()
        .filter_map(|(s, _)| s.strip_prefix("CONVERTINO-PDF-MARKER-P"))
        .map(|s| s.chars().next().unwrap())
        .collect();
    assert_eq!(marks, ['1', '2', '3', '4']);
}

fn piece(text: &str, x: f32, y: f32, size: f32) -> Piece {
    Piece {
        text: text.to_owned(),
        x,
        right: x + size * 0.5 * text.chars().count() as f32,
        y,
        size,
    }
}

#[test]
fn footnote_markers_join_their_line() {
    let mut p = vec![piece("Fact", 72.0, 100.0, 10.0)];
    p.push(piece("12", 93.0, 96.0, 6.5));
    p.push(piece("next", 72.0, 112.0, 10.0));
    let l = lines(p);
    assert_eq!(l.len(), 2, "{l:#?}");
    assert_eq!(l[0].text, "Fact¹²");
    assert!((l[0].y - 100.0).abs() < 0.01);
    // Lowered: H₂O.
    let l = lines(vec![
        piece("H", 72.0, 100.0, 10.0),
        piece("2", 77.0, 103.5, 6.5),
        piece("O", 80.5, 100.0, 10.0),
    ]);
    assert_eq!(l[0].text, "H₂O");
}

#[test]
fn spacing_by_script() {
    // Japanese glyphs a little apart still form one word.
    let ja: Vec<Piece> = "日本語"
        .chars()
        .enumerate()
        .map(|(i, c)| piece(&c.to_string(), 72.0 + i as f32 * 13.0, 100.0, 10.0))
        .collect();
    assert_eq!(lines(ja)[0].text, "日本語");
    // Arabic placed in visual order reads back in logical order.
    let units = |s: &str| s.chars().map(String::from).collect::<Vec<_>>();
    assert_eq!(fix_rtl(&units("يبرع (RTL)")), "عربي (RTL)");
    assert_eq!(fix_rtl(&units("abc مالس ملاع def")), "abc عالم سلام def");
    assert_eq!(fix_rtl(&units("plain")), "plain");
    // A ligature glyph keeps its letters in reading order.
    let lig = vec!["عربي".to_owned(), " ".to_owned(), "(RTL)".to_owned()];
    assert_eq!(fix_rtl(&lig), "عربي (RTL)");
    let pieces: Vec<Piece> = ["ي", "رب", "ع"]
        .iter()
        .enumerate()
        .map(|(i, t)| piece(t, 72.0 + i as f32 * 5.0, 100.0, 10.0))
        .collect();
    assert_eq!(lines(pieces)[0].text, "عربي");
}

#[test]
fn wide_gaps_split_cells() {
    let l = lines(vec![
        piece("Name", 72.0, 100.0, 10.0),
        piece("12", 140.0, 100.0, 10.0),
    ]);
    assert_eq!(l[0].cells.len(), 2);
    assert_eq!(l[0].text, "Name 12");
}

#[test]
fn page_numbers() {
    for yes in [
        "7",
        "7 / 12",
        "1/1",
        "- 7 -",
        "Page 7",
        "Page 7 of 12",
        "p. 3",
    ] {
        assert!(page_number(yes), "{yes}");
    }
    for no in ["2026 results", "7 cats", "Page seven", "12345", "1 / 2 / 3"] {
        assert!(!page_number(no), "{no}");
    }
}

#[test]
fn mutated_files_never_panic() {
    // A cheap fuzz: flip bytes and cut the file at many places.
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for round in 0..60 {
        let mut data = MULTI.to_vec();
        for _ in 0..(1 + round % 8) {
            let i = (next() as usize) % data.len();
            data[i] = next() as u8;
        }
        if round % 5 == 0 {
            data.truncate((next() as usize) % data.len());
        }
        if let Ok(pdf) = super::super::pdf::open(data) {
            let _ = document(&pdf, "T", |_| {});
            let page = pdf.pages().first().map(|p| {
                super::super::pdf::render_page(
                    p,
                    &hayro::RenderCache::new(),
                    &InterpreterSettings::default(),
                    0.2,
                )
            });
            drop(page);
        }
    }
}
