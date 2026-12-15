//! List numbers that do not start at one, and struck-through text.

use super::tests::{assert_text_extracts, page_count, pdf_of};
use crate::worker::doc::{Block, Document, Inline};

fn item(t: &str) -> Vec<Block> {
    vec![Block::Paragraph(vec![Inline::Text(t.into())])]
}

#[test]
fn a_numbered_list_starts_where_it_says() {
    let d = Document {
        title: "t".into(),
        blocks: vec![Block::List {
            ordered: true,
            start: 5,
            items: vec![item("alpha"), item("beta")],
        }],
    };
    let Some(pdf) = pdf_of(&d) else { return };
    assert_text_extracts(&pdf, &["5.", "alpha", "6.", "beta"]);
}

#[test]
fn struck_text_stays_in_the_pdf() {
    let d = Document {
        title: "t".into(),
        blocks: vec![Block::Paragraph(vec![
            Inline::Text("before ".into()),
            Inline::Strike(vec![Inline::Text("gone".into())]),
            Inline::Text(" after".into()),
        ])],
    };
    let Some(plain) = pdf_of(&Document {
        title: "t".into(),
        blocks: vec![Block::Paragraph(vec![Inline::Text(
            "before gone after".into(),
        )])],
    }) else {
        return;
    };
    let Some(pdf) = pdf_of(&d) else { return };
    assert_text_extracts(&pdf, &["before gone after"]);
    // The line through the text is extra drawing, so the page grows.
    assert!(pdf.len() > plain.len());
}

#[test]
fn one_long_unbroken_line_lays_out_in_linear_time() {
    // A minified JSON or log line has no break opportunity. Shaping used to
    // scan every cluster for every glyph, so 200 000 characters took over
    // three minutes; now it takes well under a second.
    let line = "x".repeat(200_000);
    let d = Document {
        title: "t".into(),
        blocks: vec![Block::Paragraph(vec![Inline::Text(line)])],
    };
    let started = std::time::Instant::now();
    let Some(pdf) = pdf_of(&d) else { return };
    let took = started.elapsed();
    assert!(took.as_secs() < 20, "took {took:?}");
    // Split between glyphs onto full lines, page after page.
    assert!(page_count(&pdf) >= 20, "{} pages", page_count(&pdf));
}

fn tall_text() -> String {
    "lorem ipsum dolor sit amet ".repeat(300)
}

#[test]
fn a_table_whose_first_row_is_taller_than_a_page_splits_once() {
    // A one-cell "box" table holding a long text. The first row is the
    // header, and repeating it on every new page left no room for anything
    // else, so pages were added until the PDF was refused as too large.
    for rows in [vec![], vec![vec![vec![Inline::Text("LAST-ROW".into())]]]] {
        let d = Document {
            title: "t".into(),
            blocks: vec![
                Block::Table {
                    header: vec![vec![Inline::Text(tall_text())]],
                    rows,
                    align: vec![],
                    spans: vec![],
                },
                Block::Paragraph(vec![Inline::Text("AFTER-THE-BOX".into())]),
            ],
        };
        let Some(pdf) = pdf_of(&d) else { return };
        assert_eq!(page_count(&pdf), 2);
        assert_text_extracts(&pdf, &["AFTER-THE-BOX"]);
    }
}

#[test]
fn a_short_header_still_repeats_on_every_page() {
    let rows: Vec<Vec<Vec<Inline>>> = (0..200)
        .map(|i| vec![vec![Inline::Text(format!("row {i}"))]])
        .collect();
    let d = Document {
        title: "t".into(),
        blocks: vec![Block::Table {
            header: vec![vec![Inline::Text("HEADING".into())]],
            rows,
            align: vec![],
            spans: vec![],
        }],
    };
    let Some(pdf) = pdf_of(&d) else { return };
    let pages = page_count(&pdf);
    assert!(pages >= 3, "{pages} pages");
    let Some(text) = super::tests::extract(&pdf) else {
        return;
    };
    assert_eq!(text.matches("HEADING").count(), pages);
}
