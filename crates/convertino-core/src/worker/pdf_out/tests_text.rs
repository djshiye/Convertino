//! List numbers that do not start at one, and struck-through text.

use super::tests::{assert_text_extracts, pdf_of};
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
